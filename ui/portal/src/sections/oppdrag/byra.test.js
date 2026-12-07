import { test } from "node:test";
import assert from "node:assert/strict";
import { finnByraer, formatOrgnr, omfangNavn, tjeneste } from "./byra.js";

const firms = [
  { name: "Tall og Tre AS", orgnr: "912345678", kind: "regnskap" },
  { name: "Revisjonshuset AS", orgnr: "998877665", kind: "revisjon" },
  { name: "Tallknuseriet AS", orgnr: "911222333", kind: "regnskap" },
];

test("an empty search lists every firm of the chosen kind", () => {
  assert.equal(finnByraer(firms, "").length, 3);
  assert.deepEqual(
    finnByraer(firms, "", "revisjon").map((f) => f.name),
    ["Revisjonshuset AS"],
  );
});

test("name matches any part, any case", () => {
  assert.deepEqual(
    finnByraer(firms, "  TALL ").map((f) => f.name),
    ["Tall og Tre AS", "Tallknuseriet AS"],
  );
});

test("orgnr matches with or without spaces, and letters never match digits", () => {
  assert.deepEqual(
    finnByraer(firms, "912 345").map((f) => f.name),
    ["Tall og Tre AS"],
  );
  assert.equal(finnByraer(firms, "91a").length, 0);
});

test("orgnr is grouped as Brønnøysund prints it", () => {
  assert.equal(formatOrgnr("912345678"), "912 345 678");
  assert.equal(formatOrgnr("12"), "12");
});

test("the scope reads as what the firm will do (#419)", () => {
  assert.equal(omfangNavn("lonn"), "Bare lønn");
  assert.equal(omfangNavn("revisor"), "Revisjon");
  assert.equal(omfangNavn("Lønnskontor"), "Egen rolle «Lønnskontor»");
  assert.equal(tjeneste("lonn"), "kjøre lønnen");
  assert.equal(tjeneste("revisor"), "revidere regnskapet");
  assert.equal(tjeneste("bokforing"), "føre regnskapet");
  assert.equal(tjeneste("Lønnskontor"), "føre regnskapet");
});
