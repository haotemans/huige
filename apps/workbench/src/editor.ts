import type { Draft, Edit } from "huige-native";

export const fields = ["positive", "negative"] as const;
export type Field = typeof fields[number];
export interface Editor {
  head: Draft;
  text: Record<Field, string>;
  conflicts: Field[];
  previous?: Draft;
}

export function openEditor(head: Draft): Editor {
  return { head, text: { positive: head.positive, negative: head.negative }, conflicts: [] };
}

export function edit(state: Editor, field: Field, value: string): Editor {
  const text = { ...state.text, [field]: value };
  const conflicts = state.conflicts.filter(f => text[f] !== state.head[f]);
  return { ...state, text, conflicts };
}

export function dirty(state: Editor): boolean {
  return fields.some(f => state.text[f] !== state.head[f]);
}

export function change(state: Editor): Edit | null {
  if (state.conflicts.length || !dirty(state)) return null;
  const patch: Edit = { expectedVersion: state.head.version };
  for (const f of fields) {
    if (state.head[f] !== state.text[f]) patch[f] = state.text[f];
  }
  return patch;
}

// A paginated Core response contains the latest complete snapshot. Never replay
// the older page over it. A reset invalidates history, not a user's pending text.
export function receive(state: Editor, head: Draft, reset = false): Editor {
  const text = { ...state.text };
  const conflicts: Field[] = [];
  for (const f of fields) {
    if (text[f] === state.head[f]) text[f] = head[f];
    else if (text[f] !== head[f] &&
        (reset || head[f] !== state.head[f] || state.conflicts.includes(f))) {
      conflicts.push(f);
    }
  }
  const changed = fields.some(f => head[f] !== state.head[f]);
  return { head, text, conflicts, previous: reset ? undefined : changed ? state.head : state.previous };
}

// A save may finish after another keystroke (including reverting to the old
// text). Its acknowledgement advances the base only, never replaces that edit.
export function saved(state: Editor, head: Draft): Editor {
  return { head, text: state.text, conflicts: [], previous: state.head };
}

export function resolve(state: Editor, field: Field, choice: "mine" | "theirs"): Editor {
  if (choice === "theirs") return edit(state, field, state.head[field]);
  return { ...state, conflicts: state.conflicts.filter(f => f !== field) };
}
