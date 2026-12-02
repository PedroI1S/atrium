import { describe, expect, it } from "vitest";
import type { ThreadState, ThreadSummary } from "../daemon/types";
import type { SavePick } from "../platform";
import { MAX_TITLE_CHARS, NOT_EXPORTED_TEXT, NO_FREE_NAME_TEXT, exportedText, type SaveDialog, cleanTitle, exportFileName, hasLiveSession, sizeLabel, mainChatLeft, pickNewPath, exportFailureText, EXISTS_TEXT } from "./thread-actions";

describe("rename: the title the daemon will keep", () => {
  it("takes the first line with text and collapses spaces", () => {
    expect(cleanTitle("  Fix   the build  ")).toBe("Fix the build");
    expect(cleanTitle("\n\n  second line\nthird")).toBe("second line");
    expect(cleanTitle("tabs\tand spaces")).toBe("tabs and spaces");
  });
  it("refuses an empty title", () => {
    expect(cleanTitle("")).toBeNull();
    expect(cleanTitle("   \n \t ")).toBeNull();
  });
  it("cuts to the daemon's limit, by characters", () => {
    const long = "é".repeat(MAX_TITLE_CHARS + 10);
    expect([...cleanTitle(long)!].length).toBe(MAX_TITLE_CHARS);
  });
});

describe("export: the suggested file name", () => {
  it("is the title with the format's extension", () => {
    expect(exportFileName("Fix the build", "markdown")).toBe("Fix the build.md");
    expect(exportFileName("Fix the build", "jsonl")).toBe("Fix the build.jsonl");
  });
  it("drops characters file systems refuse, and leading dots", () => {
    expect(exportFileName("a/b\\c:d*e?f\"g<h>i|j", "markdown")).toBe("a b c d e f g h i j.md");
    expect(exportFileName("../../etc/passwd", "jsonl")).toBe("etc passwd.jsonl");
    expect(exportFileName("line\nbreak\u0007bell", "markdown")).toBe("line break bell.md");
  });
  it("falls back to “chat” when nothing is left", () => {
    expect(exportFileName("", "markdown")).toBe("chat.md");
    expect(exportFileName("///", "jsonl")).toBe("chat.jsonl");
  });
  it("keeps names short", () => {
    expect(exportFileName("x".repeat(500), "markdown").length).toBeLessThanOrEqual(64);
  });
});

describe("end session", () => {
  const thread = (state: ThreadState) => ({ state }) as ThreadSummary;
  it("is offered while a session is live", () => {
    for (const s of ["starting", "running", "needs_approval", "needs_input", "idle"] as const) expect(hasLiveSession(thread({ type: s }))).toBe(true);
    expect(hasLiveSession(thread({ type: "paused", resets_at_ms: 1 } as ThreadState))).toBe(true);
  });
  it("is not offered once it has ended", () => {
    expect(hasLiveSession(thread({ type: "ended" }))).toBe(false);
    expect(hasLiveSession(thread({ type: "failed" } as ThreadState))).toBe(false);
    expect(hasLiveSession(thread({ type: "interrupted", cleanup: "verified" } as ThreadState))).toBe(false);
  });
});

describe("sizes", () => {
  it("reads as bytes, KB or MB", () => {
    expect(sizeLabel(12)).toBe("12 bytes");
    expect(sizeLabel(4096)).toBe("4 KB");
    expect(sizeLabel(3 * 1024 * 1024)).toBe("3.0 MB");
  });
});

describe("the main card when its chat leaves the list (round 2, minor 6)", () => {
  it("goes back to a new chat only when a listed chat leaves", () => {
    expect(mainChatLeft("t1", "t1", false, true)).toBe(true);
    expect(mainChatLeft("t1", "t1", true, true)).toBe(false);
    // Not before the list loads, nor for a chat it never listed (a new chat being created).
    expect(mainChatLeft("t1", "t1", false, false)).toBe(false);
    expect(mainChatLeft("t1", null, false, true)).toBe(false);
    expect(mainChatLeft("t2", "t1", false, true)).toBe(false);
    expect(mainChatLeft(null, "t1", false, true)).toBe(false);
  });
});

describe("export never over an existing file (round 2, minor 5; N20)", () => {
  const taken = (path: string): SavePick => {
    const slash = path.lastIndexOf("/");
    return { path, exists: true, folder: path.slice(0, slash), name: path.slice(slash + 1) };
  };
  const fresh = (path: string): SavePick => ({ ...taken(path), exists: false });
  interface Asked { title: string; name: string; folder: string | null }
  /** A scripted dialog: the picks come in order (then cancel); `freeName` is its own seam. */
  const dialog = (picks: (SavePick | null)[], freeName: SaveDialog["freeName"] = async (_folder, name) => name.replace(/( \(\d+\))?\.md$/, (_m, n) => ` (${n ? Number(/\d+/.exec(n)![0]) + 1 : 2}).md`)) => {
    const asked: Asked[] = [];
    const freed: { folder: string; name: string }[] = [];
    const seam: SaveDialog = {
      ask: async (title, name, folder) => {
        asked.push({ title, name, folder });
        return picks.shift() ?? null;
      },
      freeName: async (folder, name) => {
        freed.push({ folder, name });
        return freeName(folder, name);
      },
    };
    return { seam, asked, freed };
  };

  it("starts in the folder it is given, with the suggested name, and says nothing on success", async () => {
    const { seam, asked, freed } = dialog([fresh("/home/me/Downloads/a.md")]);
    const notes: string[] = [];
    expect(await pickNewPath(seam, "Export", "a.md", "/home/me/Downloads", (t) => notes.push(t))).toEqual({ ...fresh("/home/me/Downloads/a.md"), refused: null });
    expect(asked).toEqual([{ title: "Export", name: "a.md", folder: "/home/me/Downloads" }]);
    expect(freed).toEqual([]);
    expect(notes).toEqual([]);
  });

  it("asks without a folder when there is none yet (the platform then uses home)", async () => {
    const { seam, asked } = dialog([fresh("/h/a.md")]);
    await pickNewPath(seam, "Export", "a.md", null, () => {});
    expect(asked[0]!.folder).toBeNull();
  });

  it("reopens in the refused pick's folder with a free name and a title saying why", async () => {
    const { seam, asked, freed } = dialog([taken("/home/me/Downloads/teste manual.md"), fresh("/home/me/Downloads/teste manual (2).md")]);
    const notes: string[] = [];
    const pick = await pickNewPath(seam, "Export", "chat.md", null, (t) => notes.push(t));
    expect(pick?.path).toBe("/home/me/Downloads/teste manual (2).md");
    expect(freed).toEqual([{ folder: "/home/me/Downloads", name: "teste manual.md" }]);
    expect(asked).toEqual([
      { title: "Export", name: "chat.md", folder: null },
      { title: "Export: pick a new name", name: "teste manual (2).md", folder: "/home/me/Downloads" },
    ]);
    // Saved in the end: this note stays quiet; the export's own toast says a name was taken (exportedText).
    expect(pick?.refused).toEqual({ name: "teste manual.md", folder: "/home/me/Downloads" });
    expect(notes).toEqual([]);
  });

  it("hands back the last refused pick with the saved one, and none when nothing was refused", async () => {
    const twice = dialog([taken("/x/a.md"), taken("/x/a (2).md"), fresh("/x/a (3).md")]);
    expect((await pickNewPath(twice.seam, "Export", "a.md", null, () => {}))?.refused).toEqual({ name: "a (2).md", folder: "/x" });
    const once = dialog([fresh("/x/a.md")]);
    expect((await pickNewPath(once.seam, "Export", "a.md", null, () => {}))?.refused).toBeNull();
  });

  it("keeps refusing and suggesting: each reopened dialog gets the next free name in the refused folder", async () => {
    const { seam, asked, freed } = dialog([taken("/x/a.md"), taken("/x/a (2).md"), taken("/y/a (3).md"), fresh("/y/a (4).md")]);
    expect((await pickNewPath(seam, "Export", "a.md", "/start", () => {}))?.path).toBe("/y/a (4).md");
    // The suggestion is computed from the refused pick's folder and name, so it skips taken names.
    expect(freed).toEqual([
      { folder: "/x", name: "a.md" },
      { folder: "/x", name: "a (2).md" },
      { folder: "/y", name: "a (3).md" },
    ]);
    expect(asked.map((a) => [a.name, a.folder])).toEqual([
      ["a.md", "/start"],
      ["a (2).md", "/x"],
      ["a (3).md", "/x"],
      ["a (4).md", "/y"],
    ]);
  });

  it("never reopens with a taken name: with no free name found, the export ends with a note once the dialog has closed", async () => {
    const failing = dialog([taken("/x/a.md"), fresh("/x/never.md")], async () => {
      throw new Error("no free name like “a.md” in /x");
    });
    const notes: string[] = [];
    expect(await pickNewPath(failing.seam, "Export", "a.md", null, (t) => notes.push(t))).toBeNull();
    // The dialog was not reopened (so no taken name was suggested), and the note says why.
    expect(failing.asked.length).toBe(1);
    expect(notes).toEqual([NO_FREE_NAME_TEXT]);
  });

  it("also ends when the refused pick has no folder or no name to look for a free one in", async () => {
    for (const odd of [{ path: "a.md", exists: true, folder: null, name: null }, { path: "/x/a.md", exists: true, folder: "/x", name: null }, { path: "/x/a.md", exists: true, folder: null, name: "a.md" }]) {
      const bare = dialog([odd, fresh("/x/b.md")]);
      const notes: string[] = [];
      // The starting folder is unknown too, so nothing can be checked.
      expect(await pickNewPath(bare.seam, "Export", "chat.md", null, (t) => notes.push(t))).toBeNull();
      expect(bare.asked.length).toBe(1);
      expect(bare.freed).toEqual([]);
      expect(notes).toEqual([NO_FREE_NAME_TEXT]);
    }
  });

  it("ends when the free-name search fails on a later round too", async () => {
    let calls = 0;
    const later = dialog([taken("/x/a.md"), taken("/x/a (2).md"), fresh("/x/never.md")], async (_folder, name) => {
      if (++calls > 1) throw new Error("exhausted");
      return name.replace(".md", " (2).md");
    });
    const notes: string[] = [];
    expect(await pickNewPath(later.seam, "Export", "a.md", null, (t) => notes.push(t))).toBeNull();
    expect(later.asked.length).toBe(2);
    expect(notes).toEqual([NO_FREE_NAME_TEXT]);
  });

  it("says nothing was exported when the user cancels after a refusal, after the dialog has closed", async () => {
    const events: string[] = [];
    const seam: SaveDialog = {
      ask: async (_title, _name, _folder) => {
        events.push("ask");
        const call = events.filter((e) => e === "ask").length;
        await Promise.resolve();
        events.push("closed");
        return call === 1 ? taken("/x/a.md") : null;
      },
      freeName: async (_folder, name) => name,
    };
    expect(await pickNewPath(seam, "Export", "a.md", null, (t) => events.push(`note: ${t}`))).toBeNull();
    // The note comes only after the last dialog has closed.
    expect(events).toEqual(["ask", "closed", "ask", "closed", `note: ${NOT_EXPORTED_TEXT}`]);
  });

  it("is silent when the user cancels the first dialog", async () => {
    const notes: string[] = [];
    expect(await pickNewPath(dialog([null]).seam, "Export", "a.md", null, (t) => notes.push(t))).toBeNull();
    expect(notes).toEqual([]);
  });

  it("stops after MAX_ASKS taken names, with one note once the dialog is closed", async () => {
    const all = Array.from({ length: 10 }, () => taken("/x/a.md"));
    const { seam, asked } = dialog(all);
    const notes: string[] = [];
    expect(await pickNewPath(seam, "Export", "a.md", null, (t) => notes.push(t))).toBeNull();
    expect(asked.length).toBe(5);
    expect(notes).toEqual([NOT_EXPORTED_TEXT]);
  });

  it("says on success that a name was taken, using the last refused name; an export with no refusal keeps today's text", () => {
    const saved: SavePick = { path: "/home/me/Downloads/teste manual (2).md", exists: false, folder: "/home/me/Downloads", name: "teste manual (2).md" };
    expect(exportedText(4096, { ...saved, refused: null })).toBe("Exported 4 KB to /home/me/Downloads/teste manual (2).md");
    expect(exportedText(4096, { ...saved, refused: { name: "teste manual.md", folder: "/home/me/Downloads" } })).toBe(
      "Exported 4 KB to /home/me/Downloads/teste manual (2).md. “teste manual.md” was already in that folder.",
    );
    // Saved in another folder than the refused pick: don't claim "that folder".
    expect(exportedText(12, { ...saved, path: "/y/b.md", folder: "/y", refused: { name: "a.md", folder: "/x" } })).toBe("Exported 12 bytes to /y/b.md. “a.md” was already taken.");
    expect(exportedText(12, { ...saved, refused: { name: "a.md", folder: null } })).toContain("was already taken.");
  });

  it("words the daemon's refusal of a taken path", () => {
    expect(exportFailureText({ kind: "rejected", code: "invalid", message: "something already exists at the export path" })).toBe(`Couldn't export the chat: ${EXISTS_TEXT}`);
    expect(exportFailureText({ kind: "rejected", code: "invalid", message: "the export folder doesn't exist" })).toBe("Couldn't export the chat: the export folder doesn't exist");
  });
});
