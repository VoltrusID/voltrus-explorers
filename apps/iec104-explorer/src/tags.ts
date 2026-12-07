// The station/IOA tag list: names and units for addresses, as a substation's signal list has them.
// CSV: name,ca,ioa,type,unit,description,group

export interface Tag {
  name: string;
  ca: number;
  ioa: number;
  /** Expected type ID (0 = any). */
  type: number;
  unit: string;
  description: string;
  /** Interrogation group (0 = station only). */
  group: number;
}

export const CSV_HEADER = "name,ca,ioa,type,unit,description,group";

function quote(field: string): string {
  return /[",\n\r]/.test(field) ? `"${field.replace(/"/g, '""')}"` : field;
}

export function tagsToCsv(tags: Tag[]): string {
  const lines = tags.map((t) => [t.name, t.ca, t.ioa, t.type, t.unit, t.description, t.group].map((f) => quote(String(f))).join(","));
  return [CSV_HEADER, ...lines].join("\n") + "\n";
}

/** Split one CSV line, honouring quotes. */
function splitLine(line: string): string[] {
  const out: string[] = [];
  let field = "";
  let quoted = false;
  for (let i = 0; i < line.length; i++) {
    const c = line[i];
    if (quoted) {
      if (c === '"' && line[i + 1] === '"') { field += '"'; i++; }
      else if (c === '"') quoted = false;
      else field += c;
    } else if (c === '"') quoted = true;
    else if (c === ",") { out.push(field); field = ""; }
    else field += c;
  }
  out.push(field);
  return out;
}

/** Parse a tag list. Columns are found by header name, so extra or reordered columns work; name, ca and ioa are required. */
export function parseTagsCsv(text: string): { tags: Tag[]; errors: string[] } {
  const lines = text.replace(/^﻿/, "").split(/\r?\n/).filter((l) => l.trim() !== "");
  if (lines.length === 0) return { tags: [], errors: ["The file is empty"] };
  const header = splitLine(lines[0]).map((h) => h.trim().toLowerCase());
  const col = (name: string) => header.indexOf(name);
  for (const required of ["name", "ca", "ioa"]) {
    if (col(required) < 0) return { tags: [], errors: [`Missing column "${required}" (header: ${CSV_HEADER})`] };
  }
  const tags: Tag[] = [];
  const errors: string[] = [];
  const seen = new Set<string>();
  lines.slice(1).forEach((line, i) => {
    const f = splitLine(line);
    const get = (name: string) => (col(name) >= 0 ? (f[col(name)] ?? "").trim() : "");
    const num = (name: string, max: number) => {
      const s = get(name);
      if (s === "") return 0;
      const n = Number(s);
      return Number.isInteger(n) && n >= 0 && n <= max ? n : NaN;
    };
    const tag: Tag = {
      name: get("name"),
      ca: num("ca", 65535),
      ioa: num("ioa", 16777215),
      type: num("type", 255),
      unit: get("unit"),
      description: get("description"),
      group: num("group", 16),
    };
    const row = i + 2;
    if (!tag.name) return errors.push(`Line ${row}: no name`);
    if (get("ca") === "" || Number.isNaN(tag.ca)) return errors.push(`Line ${row}: CA must be 0-65535`);
    if (get("ioa") === "" || Number.isNaN(tag.ioa)) return errors.push(`Line ${row}: IOA must be 0-16777215`);
    if (Number.isNaN(tag.type) || Number.isNaN(tag.group)) return errors.push(`Line ${row}: type 0-255 and group 0-16`);
    const key = `${tag.ca}:${tag.ioa}`;
    if (seen.has(key)) return errors.push(`Line ${row}: CA ${tag.ca} IOA ${tag.ioa} listed twice`);
    seen.add(key);
    tags.push(tag);
  });
  return { tags, errors };
}

export function tagIndex(tags: Tag[]): Map<string, Tag> {
  return new Map(tags.map((t) => [`${t.ca}:${t.ioa}`, t]));
}
