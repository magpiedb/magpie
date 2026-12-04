// The input and output of a span as messages. The server writes the messages of a model call as lines
// `role: text` (`system: Be brief.\nuser: Hello`, crates/server/src/genai.rs); a line that starts with a known role
// starts a new message, and the lines after it belong to it. A text that does not start with a role is one block.

export interface Message {
  /** `system`, `user`, `assistant`, `tool`, ...; null: the text has no role. */
  role: string | null;
  text: string;
}

const ROLE = /^(system|user|assistant|tool|developer|model|human|ai|function):[ \t]?/i;

export function messages(text: string | undefined | null): Message[] {
  if (!text) return [];
  const lines = text.split('\n');
  if (!ROLE.test(lines[0])) return [{ role: null, text }];
  const out: Message[] = [];
  for (const line of lines) {
    const m = ROLE.exec(line);
    if (m) out.push({ role: m[1].toLowerCase(), text: line.slice(m[0].length) });
    else out[out.length - 1].text += '\n' + line;
  }
  return out;
}

const LABELS: Record<string, string> = { system: 'System', user: 'User', assistant: 'Assistant', tool: 'Tool', developer: 'Developer', model: 'Model', human: 'User', ai: 'Assistant', function: 'Tool' };

export function roleLabel(role: string | null, fallback: string): string {
  return role ? (LABELS[role] ?? role) : fallback;
}

/** A text that is JSON or a list of `key: value` lines: shown in the code style. */
export function looksLikeData(text: string): boolean {
  const t = text.trim();
  if (/^[[{]/.test(t)) {
    try {
      JSON.parse(t);
      return true;
    } catch {
      /* not JSON */
    }
  }
  const lines = t.split('\n');
  return lines.length > 0 && lines.every((l) => /^[\w.-]{1,64}: /.test(l));
}

/** The attributes of a span as flat `key -> value text` rows, in their order (`a.b.c` for nested objects). */
export function flatten(value: unknown, prefix = '', out: [string, string][] = [], depth = 0): [string, string][] {
  if (value && typeof value === 'object' && !Array.isArray(value) && depth < 16) {
    const entries = Object.entries(value as Record<string, unknown>);
    if (!entries.length && prefix) out.push([prefix, '{}']);
    for (const [k, v] of entries) flatten(v, prefix ? `${prefix}.${k}` : k, out, depth + 1);
  } else if (prefix) {
    out.push([prefix, typeof value === 'string' ? value : JSON.stringify(value)]);
  }
  return out;
}
