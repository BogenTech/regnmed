import { test } from "node:test";
import assert from "node:assert/strict";
import { readText } from "./tekstfil.js";

test("a CSV reads the same from UTF-8 and from Excel's Windows-1252", async () => {
  assert.equal(await readText(new Blob(["Brød;Rømme"])), "Brød;Rømme");
  const latin = new Uint8Array([0x42, 0x72, 0xf8, 0x64]);
  assert.equal(await readText(new Blob([latin])), "Brød");
});
