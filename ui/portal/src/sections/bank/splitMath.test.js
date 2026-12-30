import test from "node:test";
import assert from "node:assert/strict";
import { invoiceAmount, leftToPlace, reportRows, rowAmounts, suggestInvoices } from "./splitMath.js";

test("the untouched row takes the rest, also when the provider kept a fee", () => {
  const rows = [{ amount: "1 000,00" }, { amount: null }];
  assert.deepEqual(rowAmounts(rows, 97000), [100000, -3000]);
  assert.equal(leftToPlace(rows, 97000), 0);
});

test("a payout report becomes the sales less refunds, the fee and the rest", () => {
  const sums = { sales_ore: 110000, refunds_ore: -10000, fees_ore: -3000, other_ore: 0, to: "2026-12-14" };
  const date = "2026-12-17";
  assert.deepEqual(reportRows({ periods: [sums] }, date), [
    { ore: 100000, type: "sale", date },
    { ore: -3000, type: "fee", date },
  ]);
  assert.deepEqual(reportRows({ periods: [{ ...sums, fees_ore: 0, other_ore: 500 }] }, date).map((r) => r.ore), [100000, 500]);
});

test("sales from an earlier VAT period or year keep their own day", () => {
  const p = (to, sales_ore) => ({ sales_ore, refunds_ore: 0, fees_ore: 0, other_ore: 0, to });
  const dates = (periods, booked) => reportRows({ periods }, booked).map((r) => r.date);
  assert.deepEqual(dates([p("2026-12-31", 1), p("2027-01-02", 1)], "2027-01-04"), ["2026-12-31", "2027-01-04"]);
  assert.deepEqual(dates([p("2026-10-31", 1)], "2026-11-02"), ["2026-10-31"]);
  assert.deepEqual(dates([p("2026-01-31", 1)], "2026-02-02"), ["2026-02-02"]);
  assert.deepEqual(dates([p(null, 1)], "2026-02-02"), ["2026-02-02"]);
});

test("typed rows leave what is missing, and text that is no amount is null", () => {
  assert.equal(leftToPlace([{ amount: "300" }, { amount: "150" }], 50000), 5000);
  assert.deepEqual(rowAmounts([{ amount: "300" }, { amount: "x" }], 50000), [30000, null]);
});

test("a picked invoice takes what is open on it, and never more than the money left", () => {
  // The first of several invoices in one payment, then the last one.
  assert.equal(invoiceAmount([{ amount: null }], 0, 375000, 125000), 125000);
  assert.equal(invoiceAmount([{ amount: "1 250,00" }, { amount: null }], 1, 375000, 250000), null);
  // A part payment.
  assert.equal(invoiceAmount([{ amount: null }], 0, 50000, 125000), null);
  // A payout already split: the whole invoice, so the rest is the fee.
  assert.equal(invoiceAmount([{ amount: "970,00" }, { amount: null }], 0, 97000, 100000), 100000);
});

test("invoices are suggested only when the line names them and one set adds up", () => {
  const inv = (invoice_no, party_no, party_name, remaining_ore) => ({ invoice_no, party_no, party_name, remaining_ore, kid: "9" + invoice_no });
  const open = [inv(101, "1", "Fjord & Fjell AS", 10000), inv(102, "1", "Fjord & Fjell AS", 25000), inv(103, "1", "Fjord & Fjell AS", 70000), inv(104, "2", "Ola Nordmann", 35000)];
  const got = (description, amount_ore, reference = null, from = open) => suggestInvoices(from, { description, reference, amount_ore }).map((f) => f.invoice_no);

  assert.deepEqual(got("Betaling faktura 101 og 102", 35000), [101, 102]);
  assert.deepEqual(got("Innbetaling", 70000, "9103"), [103]);
  // The customer's name, without the company form and whatever the case.
  assert.deepEqual(got("Fra: FJORD & FJELL", 35000), [101, 102]);
  assert.deepEqual(got("OLA NORDMANN · husleie", 35000), [104]);

  // An amount alone, part of a word or number, and a sum that is not there.
  assert.deepEqual(got("Innbetaling", 35000), []);
  assert.deepEqual(got("Fjordline 1010", 10000), []);
  assert.deepEqual(got("Fjord & Fjell AS", 34000), []);
  // It names one invoice, and another one has the amount.
  assert.deepEqual(got("Fjord & Fjell faktura 101", 25000), []);
  // Two answers: two equal invoices, or two customers named.
  assert.deepEqual(got("Ola Nordmann", 35000, null, [...open, inv(105, "2", "Ola Nordmann", 35000)]), []);
  assert.deepEqual(got("Ola Nordmann for Fjord & Fjell", 45000), []);
  // Too many open invoices to try.
  const many = Array.from({ length: 13 }, (_, i) => inv(200 + i, "3", "Mange AS", 2 ** i * 100));
  assert.deepEqual(got("Mange AS", 100, null, many), []);
  assert.deepEqual(got("Mange AS", 100, null, many.slice(0, 12)), [200]);
});
