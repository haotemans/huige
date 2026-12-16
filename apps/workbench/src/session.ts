import { cleanup, signal } from "nsh";
import type { Draft, Studio } from "huige-native";
import { type Editor, type Field, change, dirty, edit, fields, openEditor, receive, resolve, saved } from "./editor";

const POLL_MS = 300;
const SAVE_MS = 360;

export function session(studio: Studio) {
  const state = signal<Editor | null>(null);
  const busy = signal(false);
  const composing = signal<Field | null>(null);
  const readError = signal(false);
  const writeError = signal("");
  const highlight = signal<Field[]>([]);
  const pending = () => !!state() && dirty(state()!);
  const ready = () => !!state() && !busy() && !composing() && !readError();
  const clean = () => ready() && !pending();
  let cursor = "";
  let disposed = false;
  let epoch = 0;
  let saveTimer = 0;
  let flashTimer = 0;
  let pollTimer = 0;
  let deferred: Draft | undefined;

  function schedule() {
    clearTimeout(saveTimer);
    if (pending() && ready() && !writeError() && !state()!.conflicts.length) {
      saveTimer = setTimeout(() => void save(), SAVE_MS);
    }
  }

  function accept(head: Draft, reset = false) {
    const before = state();
    const next = before ? receive(before, head, reset) : openEditor(head);
    state.set(next);
    if (!before) return;
    const updated = fields.filter(f => before.text[f] !== next.text[f]);
    if (updated.length) {
      highlight.set(updated);
      clearTimeout(flashTimer);
      flashTimer = setTimeout(() => highlight.set([]), 1100);
    }
    if (!dirty(next) || next.conflicts.length) writeError.set("");
    schedule();
  }

  async function poll() {
    if (disposed) return;
    let delay = POLL_MS;
    const before = epoch;
    try {
      if (busy() || composing()) return;
      // Avoid accepting an old read if a local write started during await.
      const valid = () => !disposed && !composing() && before === epoch;
      if (!cursor) {
        const head = await studio.snapshot();
        if (!valid()) return;
        cursor = head.version;
        accept(head);
      } else {
        const page = await studio.changes(cursor);
        if (!valid()) return;
        if (page) {
          cursor = page.nextVersion;
          accept(page.snapshot, page.reset);
          if (page.hasMore) delay = 10;
        }
      }
      if (readError()) {
        readError.set(false);
        schedule();
      }
    } catch {
      if (!disposed && before === epoch) readError.set(true);
      delay = 1500;
    } finally {
      if (!disposed) pollTimer = setTimeout(() => void poll(), delay);
    }
  }

  async function send(request: () => Promise<Draft>, manual: boolean) {
    if (!ready()) return;
    epoch++;
    busy.set(true);
    writeError.set("");
    try {
      const result = await request();
      if (disposed) return;
      cursor = result.version;
      if (manual) state.set(saved(state()!, result));
      else if (composing()) deferred = result;
      else accept(result);
    } catch (error) {
      // Do not resend a failed or uncertain write. Poll refreshes the CAS
      // base; conflicting fields still require explicit reconciliation.
      if (!disposed) writeError.set(error instanceof Error ? error.message : String(error));
    } finally {
      if (!disposed) {
        busy.set(false);
        schedule();
      }
    }
  }

  async function save() {
    if (!ready()) return;
    const patch = change(state()!);
    if (patch) await send(() => studio.patch(patch), true);
  }

  function input(field: Field, value: string) {
    if (!state()) return;
    state.set(edit(state()!, field, value));
    writeError.set("");
    schedule();
  }

  function compose(field: Field, active: boolean) {
    if (active) {
      composing.set(field);
      clearTimeout(saveTimer);
      return;
    }
    if (composing() !== field) return;
    // NSH sends the final onChange before the end of composition.
    composing.set(null);
    if (deferred) {
      accept(deferred);
      deferred = undefined;
    }
    schedule();
  }

  function choose(field: Field, choice: "mine" | "theirs") {
    if (!ready()) return;
    state.set(resolve(state()!, field, choice));
    writeError.set("");
    schedule();
  }

  function undo() {
    const head = state()?.head;
    const target = head?.undoVersion;
    if (clean() && head && target) void send(() => studio.undo(head.version, target), false);
  }

  function brief(model: string, text: string) {
    if (!clean() || !text.trim()) return;
    const expected = state()!.head.version;
    void send(() => studio.writeBrief(expected, model, text), false);
  }

  cleanup(() => {
    disposed = true;
    clearTimeout(saveTimer);
    clearTimeout(pollTimer);
    clearTimeout(flashTimer);
  });
  void poll();
  return { state, busy, composing, readError, writeError, highlight, pending, ready, clean,
    input, compose, choose, save, undo, brief };
}
