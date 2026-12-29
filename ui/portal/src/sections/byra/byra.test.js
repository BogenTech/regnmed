import { test } from "node:test";
import assert from "node:assert/strict";
import { omfangNavn, delKlienter, klientOmfang, naarKlient } from "./byra.js";

test("omfangNavn names what an engagement covers", () => {
  assert.equal(omfangNavn("bokforing"), "Regnskapsføring");
  assert.equal(omfangNavn("lonn"), "Bare lønn");
  assert.equal(omfangNavn("revisor"), "Revisjon");
  assert.equal(omfangNavn("Lønnskontor"), "Egen rolle «Lønnskontor»");
});

test("delKlienter splits active from ended, by name, valid_to exclusive", () => {
  const { aktive, avsluttede } = delKlienter(
    [
      { company: "Øst AS", valid_to: null },
      { company: "Alfa AS", valid_to: "2026-11-16" },
      { company: "Beta AS", valid_to: "2026-12-01" },
      { company: "Ågot AS", valid_to: null },
    ],
    "2026-11-16",
  );
  assert.deepEqual(
    aktive.map((e) => e.company),
    ["Beta AS", "Øst AS", "Ågot AS"],
  );
  assert.deepEqual(
    avsluttede.map((e) => e.company),
    ["Alfa AS"],
  );
});

import { arbeid, etterArbeid } from "./byra.js";

test("arbeid lists what waits, leaves out what the caller cannot see", () => {
  const kr = (ore) => String(ore / 100);
  const linjer = arbeid(
    {
      next_deadline: { label: "2. termin 2026", date: "2026-06-10", sent: false },
      overdue_count: 2,
      overdue_ore: 1250000,
      inbox_waiting: 1,
      bank_unmatched: null,
    },
    "2026-06-05",
    kr,
  );
  assert.deepEqual(
    linjer.map((l) => [l.til, l.tekst, l.detalj ?? "", !!l.haster]),
    [
      ["mva", "Mva 2. termin 2026", "frist om 5 dager", true],
      ["faktura?status=overdue", "2 forfalte fakturaer", "12500 kr", true],
      ["bilag", "1 bilag i innboksen", "", false],
    ],
  );
  assert.deepEqual(arbeid({ inbox_waiting: 0, bank_unmatched: 0, overdue_count: 0 }, "2026-06-05", kr), []);
  assert.equal(
    arbeid({ next_deadline: { label: "1. termin", date: "2026-04-10", sent: true } }, "2026-04-01", kr)[0].haster,
    false,
  );
});

test("arbeid: a bank consent about to run out stands beside the lines to reconcile", () => {
  const linjer = arbeid({ bank_unmatched: 2, bank_consent_until: "2026-06-08" }, "2026-06-05", String);
  assert.deepEqual(
    linjer.map((l) => [l.til, l.tekst, !!l.haster]),
    [
      ["bank", "Forny samtykket til banken", true],
      ["bank", "2 bankposter å avstemme", false],
    ],
  );
  assert.deepEqual(arbeid({ bank_consent_until: "2026-12-01" }, "2026-06-05", String), []);
});

test("etterArbeid: nearest deadline, then most waiting, then name", () => {
  const k = (id, company) => ({ company_id: id, company });
  const arbeidPer = {
    a: { next_deadline: { date: "2026-06-10", sent: false }, inbox_waiting: 1 },
    b: { next_deadline: { date: "2026-06-10", sent: false }, inbox_waiting: 5 },
    c: { next_deadline: { date: "2026-04-10", sent: true }, bank_unmatched: 9 },
    d: { next_deadline: { date: "2026-08-31", sent: false } },
  };
  const navn = etterArbeid([k("c", "Cæsar"), k("e", "Eple"), k("a", "Alfa"), k("d", "Delta"), k("b", "Beta")], arbeidPer).map(
    (x) => x.company,
  );
  assert.deepEqual(navn, ["Beta", "Alfa", "Delta", "Cæsar", "Eple"]);
});

test("klientOmfang: null is all, a list is only those, an admin is always all", () => {
  const aktive = [{ company_id: "a" }, { company_id: "b" }, { company_id: "c" }];
  assert.equal(klientOmfang({ rolle: "ansatt", klienter: null }, aktive), "Alle klienter");
  assert.equal(klientOmfang({ rolle: "ansatt", klienter: ["a", "ended"] }, aktive), "1 av 3 klienter");
  assert.equal(klientOmfang({ rolle: "ansatt", klienter: [] }, aktive), "Ingen klienter");
  assert.equal(klientOmfang({ rolle: "admin", klienter: ["a"] }, aktive), "Alle klienter");
  assert.equal(naarKlient({ rolle: "ansatt", klienter: ["a"] }, "b"), false);
  assert.equal(naarKlient({ rolle: "admin", klienter: ["a"] }, "b"), true);
});
