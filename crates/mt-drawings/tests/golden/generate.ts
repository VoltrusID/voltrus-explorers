// Golden outputs for mt-drawings, from Voltrus Commissioning's reference parser.
// usage: bun gen.ts <commissioning src/shared dir> <out dir> <file>...
import { readFileSync, writeFileSync } from "node:fs";
import { basename } from "node:path";
const [shared, outDir, ...files] = process.argv.slice(2);
const { parseDrawing, decodeText } = await import(`${shared}/drawings/parse.ts`);
const { readXlsxRows } = await import(`${shared}/drawings/xlsx.ts`);
const { readXlsRows } = await import(`${shared}/drawings/xls.ts`);
const { readDxf } = await import(`${shared}/drawings/dxf.ts`);
const { parseCadDrawings } = await import(`${shared}/drawings/cad.ts`);
for (const f of files) {
  const name = basename(f);
  const b = new Uint8Array(readFileSync(f));
  const lower = name.toLowerCase();
  let r;
  if (lower.endsWith(".xlsx")) r = parseDrawing(name, { rows: readXlsxRows(b) });
  else if (lower.endsWith(".xls")) r = parseDrawing(name, { rows: readXlsRows(b) });
  else if (lower.endsWith(".dxf")) r = parseCadDrawings([{ name, inserts: readDxf(decodeText(b)).inserts }]);
  else r = parseDrawing(name, { text: decodeText(b) });
  writeFileSync(`${outDir}/${name}.expected.json`, JSON.stringify(r, null, 2) + "\n");
  console.log(name, r.format, r.points.length, "points", r.errors.length, "errors");
}
