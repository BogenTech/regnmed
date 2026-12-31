//! Reads the report a payment provider makes for its payouts, so one bank
//! line becomes the sales, the refunds and the fee behind it (docs/bank.md).
//!
//! Two documented layouts, told apart by their column names:
//! - Vipps MobilePay "Oppgjørsrapport" as CSV, Norwegian or English. A
//!   timeline of the balance per sales unit: the rows since the previous
//!   payout are what the next payout is made of.
//! - Stripe "Payout reconciliation", itemized CSV: one row per transaction,
//!   with the payout's id on it.
//!
//! Nothing is guessed. The payout must be the bank line's amount to the øre
//! and the rows must add up to it; what is neither sale, refund nor fee
//! comes back as `other_ore` for a person to place.

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};

use crate::csvutil::{next_record, parse_amount, parse_date, read_header};
use crate::money::Ore;

/// One payout.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Payout {
    pub provider: &'static str,
    /// The provider's number for the payout; Vipps writes it on the bank line.
    pub reference: String,
    /// What reached the bank.
    pub amount_ore: i64,
    /// The day the provider expected the money in the bank, when it says so.
    pub arrives: Option<NaiveDate>,
    /// Per year and two-month VAT period of the transactions: sales belong
    /// to the period they were made in, not the one the money arrived in.
    pub periods: BTreeMap<(i32, u32), Sums>,
}

/// Signed as they moved the balance: sales up, refunds and fees down.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sums {
    pub sales_ore: i64,
    pub refunds_ore: i64,
    pub fees_ore: i64,
    /// Disputes, corrections, top-ups.
    pub other_ore: i64,
    /// First and last day of the transactions.
    pub first: Option<NaiveDate>,
    pub last: Option<NaiveDate>,
}

impl Sums {
    fn parts_ore(&self) -> i64 {
        self.sales_ore + self.refunds_ore + self.fees_ore + self.other_ore
    }
    fn saw(&mut self, day: Option<NaiveDate>) {
        self.first = self.first.into_iter().chain(day).min();
        self.last = self.last.into_iter().chain(day).max();
    }
}

impl Payout {
    pub fn total(&self) -> Sums {
        let mut total = Sums::default();
        for p in self.periods.values() {
            total.sales_ore += p.sales_ore;
            total.refunds_ore += p.refunds_ore;
            total.fees_ore += p.fees_ore;
            total.other_ore += p.other_ore;
            total.saw(p.first);
            total.saw(p.last);
        }
        total
    }

    /// The sums of the period `day` is in; a row without a day has its own.
    fn on(&mut self, day: Option<NaiveDate>) -> &mut Sums {
        let period = day.map_or((0, 0), |d| (d.year(), d.month().div_ceil(2)));
        let sums = self.periods.entry(period).or_default();
        sums.saw(day);
        sums
    }
}

/// The payout behind a bank line. The error is Norwegian and says what to
/// do: the person who chose the file reads it.
pub fn payout_for(
    file: &[u8],
    amount_ore: i64,
    bank_text: &str,
    booked: NaiveDate,
) -> Result<Payout, String> {
    if file.starts_with(b"PK") {
        return Err("Dette er en Excel-fil. Last ned rapporten som CSV i stedet.".into());
    }
    let text = std::str::from_utf8(file)
        .map_err(|_| "Filen kan ikke leses som tekst. Last ned rapporten som CSV.")?;
    let payouts = parse(text)?;
    // Vipps writes "Utb. 2000001 Vippsnr 12345" on the bank line. When it is
    // there the number decides, or last week's equal payout would do.
    let words: Vec<String> = bank_text
        .split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .collect();
    let numbered = words.iter().any(|w| w == "vippsnr");
    let mut hits: Vec<&Payout> = payouts
        .iter()
        .filter(|p| p.amount_ore == amount_ore && (!numbered || words.contains(&p.reference)))
        .collect();
    // Subscriptions give payouts of the same amount: the day tells them apart.
    if hits.len() > 1 && hits.iter().filter(|p| p.arrives == Some(booked)).count() == 1 {
        hits.retain(|p| p.arrives == Some(booked));
    }
    if hits.len() > 1 {
        return Err(format!(
            "Rapporten har flere utbetalinger på {} kr, og verken bankteksten eller datoen sier hvilken. \
             Last ned en rapport med bare denne utbetalingen.",
            Ore(amount_ore)
        ));
    }
    let Some(hit) = hits.pop() else {
        return Err(format!(
            "Rapporten har ingen utbetaling i norske kroner på {} kr som passer med bankposten. \
             Sjekk at den dekker dagene før pengene kom i banken.",
            Ore(amount_ore)
        ));
    };
    let parts_ore = hit.total().parts_ore();
    if parts_ore != hit.amount_ore {
        return Err(format!(
            "Salg, refusjoner og gebyrer i rapporten blir {} kr, men utbetalingen er {} kr. \
             Last ned en rapport som også dekker dagene fra forrige utbetaling.",
            Ore(parts_ore),
            Ore(hit.amount_ore)
        ));
    }
    Ok(hit.clone())
}

fn parse(text: &str) -> Result<Vec<Payout>, String> {
    let (header, mut lines) = read_header(text).ok_or("Filen er tom.")?;
    let column = |names: &[&str]| {
        header
            .headers
            .iter()
            .position(|h| names.contains(&h.as_str()))
    };
    let mut rows = Vec::new();
    while let Some(record) = next_record(&mut lines, header.delimiter) {
        if !record.closed {
            return Err("Filen slutter midt i en rad. Last den ned på nytt.".into());
        }
        if record.fields.iter().any(|f| !f.trim().is_empty()) {
            rows.push(record.fields);
        }
    }

    let vipps = (
        column(&["type"]),
        column(&["belop", "amount"]),
        column(&["valuta", "currency"]),
        column(&["utbetalingsnummer", "payout number"]),
        column(&["msnvippsnummer", "msnvipps number"]),
        column(&["bokforingsdato", "booking date"]),
    );
    if let (Some(kind), Some(amount), Some(currency), Some(number), Some(unit), Some(day)) = vipps {
        return vipps_payouts(&rows, [kind, amount, currency, number, unit, day]);
    }
    let stripe = (
        column(&["reportingcategory"]),
        column(&["gross"]),
        column(&["fee"]),
        column(&["currency"]),
    );
    if let (Some(kind), Some(gross), Some(fee), Some(currency)) = stripe {
        let id = column(&["automaticpayoutid"]);
        let day = column(&["created", "createdutc"]);
        let arrives = column(&["automaticpayouteffectiveat"]);
        return stripe_payouts(&rows, [kind, gross, fee, currency], id, day, arrives);
    }
    Err(
        "Kjenner ikke igjen rapporten. regnmed leser oppgjørsrapporten fra Vipps og \
         «Payout reconciliation» (itemized) fra Stripe, begge som CSV."
            .into(),
    )
}

fn cell(row: &[String], column: usize) -> &str {
    row.get(column).map_or("", |s| s.trim())
}

fn amount(row: &[String], column: usize) -> Result<i64, String> {
    parse_amount(cell(row, column)).map_err(|raw| format!("Ugyldig beløp «{raw}» i rapporten."))
}

/// The day of `2025-03-01` or `2025-03-01 05:36:00`.
fn date(row: &[String], column: usize) -> Option<NaiveDate> {
    parse_date(cell(row, column).get(..10)?).ok()
}

fn vipps_payouts(rows: &[Vec<String>], columns: [usize; 6]) -> Result<Vec<Payout>, String> {
    let [kind, amount_col, currency, number, unit, day] = columns;
    // Per sales unit: each has its own balance and its own payouts.
    let mut open: BTreeMap<&str, Payout> = BTreeMap::new();
    let mut payouts = Vec::new();
    for row in rows {
        let ore = amount(row, amount_col)?;
        let current = open.entry(cell(row, unit)).or_default();
        // The fee column on a sale is information. "Gebyrer fratrukket" is
        // what was held back; invoiced fees never touch the payout.
        let kind = cell(row, kind);
        if matches!(kind, "Utbetaling planlagt" | "Payout scheduled") {
            let done = std::mem::take(current);
            if cell(row, currency) == "NOK" {
                payouts.push(Payout {
                    provider: "Vipps",
                    reference: cell(row, number).to_string(),
                    amount_ore: -ore,
                    ..done
                });
            }
            continue;
        }
        let sums = current.on(date(row, day));
        *match kind {
            "Belastning" | "Capture" => &mut sums.sales_ore,
            "Refusjon" | "Refund" => &mut sums.refunds_ore,
            "Gebyrer fratrukket" | "Fees retained" => &mut sums.fees_ore,
            _ => &mut sums.other_ore,
        } += ore;
    }
    Ok(payouts)
}

fn stripe_payouts(
    rows: &[Vec<String>],
    [kind, gross, fee, currency]: [usize; 4],
    id: Option<usize>,
    day: Option<usize>,
    arrives: Option<usize>,
) -> Result<Vec<Payout>, String> {
    let mut payouts: BTreeMap<&str, Payout> = BTreeMap::new();
    for row in rows {
        let category = cell(row, kind);
        // The payout itself is the sum of the others.
        if !cell(row, currency).eq_ignore_ascii_case("nok") || category == "payout" {
            continue;
        }
        let reference = id.map_or("", |c| cell(row, c));
        let p = payouts.entry(reference).or_insert_with(|| Payout {
            provider: "Stripe",
            reference: reference.to_string(),
            arrives: arrives.and_then(|c| date(row, c)),
            ..Payout::default()
        });
        let (gross_ore, fee_ore) = (amount(row, gross)?, amount(row, fee)?);
        p.amount_ore += gross_ore - fee_ore;
        let sums = p.on(day.and_then(|c| date(row, c)));
        sums.fees_ore -= fee_ore;
        *match category {
            "charge" => &mut sums.sales_ore,
            "refund" | "refund_failure" | "partial_capture_reversal" => &mut sums.refunds_ore,
            "fee" => &mut sums.fees_ore,
            _ => &mut sums.other_ore,
        } += gross_ore;
    }
    Ok(payouts.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOOKED: NaiveDate = NaiveDate::from_ymd_opt(2027, 1, 4).unwrap();

    /// The layout of Vipps MobilePay's published example report.
    const VIPPS: &str = "\
Salgssted,MSN/Vippsnummer,Land,Betalingsløsning,Tidspunkt,Bokføringsdato,Type,Beløp,Balanse,Gebyr,Nettobeløp,Valuta,Kundens navn,Kundens telefonnummer,Melding,Kategori,PSP-referanse,Ordre-ID/Referanse,Utbetalingsnummer,Bankkonto for utbetaling,Planlagt utbetalingsdato
Butikk,12345,Norge,Checkout,2026-12-30 05:36:00,2026-12-30,Belastning,1100.00,1100.00,-30.00,1070.00,NOK,,,\"Takk, og
hei\",,1,A,,,
Butikk,12345,Norge,Checkout,2026-12-31 05:36:00,2026-12-31,Refusjon,-100.00,1000.00,,-100.00,NOK,,,,,2,B,,,
Butikk,12345,Norge,,2027-01-01 04:36:00,2026-12-31,Gebyrer fratrukket,-30.00,970.00,,,NOK,,,,,3,C,,,
Butikk,12345,Norge,,2027-01-01 00:00:00,2026-12-31,Utbetaling planlagt,-970.00,0.00,,,NOK,,,,,4,Utb. 2000001 Vippsnr 12345,2000001,NO44,2027-01-04
Butikk,12345,Norge,Checkout,2027-01-02 05:36:00,2027-01-02,Belastning,50.00,50.00,-1.00,49.00,NOK,,,,,5,D,,,
Kiosk,777,Norge,Checkout,2026-12-31 05:36:00,2026-12-31,Belastning,970.00,970.00,-9.00,961.00,NOK,,,,,6,E,,,
Kiosk,777,Norge,,2027-01-01 00:00:00,2026-12-31,Utbetaling planlagt,-970.00,0.00,,,NOK,,,,,7,Utb. 2000009 Vippsnr 777,2000009,NO44,2027-01-04
Butikk,12345,Norge,,2027-01-03 00:00:00,2027-01-02,Korreksjon,5.00,55.00,,5.00,NOK,,,,,8,F,,,
Butikk,12345,Norge,,2027-01-03 00:00:00,2027-01-02,Utbetaling planlagt,-55.00,0.00,,,NOK,,,,,9,Utb. 2000002 Vippsnr 12345,2000002,NO44,2027-01-05
";

    fn day(s: &str) -> Option<NaiveDate> {
        s.parse().ok()
    }

    #[test]
    fn a_vipps_payout_is_the_rows_since_the_last_one_of_that_sales_unit() {
        let hit = payout_for(
            VIPPS.as_bytes(),
            97_000,
            "Utb. 2000001 Vippsnr 12345",
            BOOKED,
        )
        .unwrap();
        assert_eq!((hit.provider, hit.reference.as_str()), ("Vipps", "2000001"));
        assert_eq!(
            hit.total(),
            Sums {
                sales_ore: 110_000,
                refunds_ore: -10_000,
                fees_ore: -3_000,
                other_ore: 0,
                first: day("2026-12-30"),
                last: day("2026-12-31"),
            }
        );
        // The other unit's fees are invoiced: nothing was held back.
        let hit = payout_for(VIPPS.as_bytes(), 97_000, "Utb. 2000009 Vippsnr 777", BOOKED).unwrap();
        assert_eq!((hit.total().sales_ore, hit.total().fees_ore), (97_000, 0));
        // A correction is nobody's sale.
        let hit = payout_for(VIPPS.as_bytes(), 5_500, "", BOOKED).unwrap();
        assert_eq!((hit.total().sales_ore, hit.total().other_ore), (5_000, 500));
    }

    #[test]
    fn sales_are_kept_apart_per_vat_period() {
        // One payout of sales on both sides of New Year.
        let weekly: String = VIPPS
            .lines()
            .enumerate()
            .filter(|(i, _)| ![5, 7, 8].contains(i))
            .map(|(_, l)| format!("{}\n", l.replace("-55.00", "-1025.00")))
            .collect();
        let hit = payout_for(weekly.as_bytes(), 102_500, "", BOOKED).unwrap();
        let sums: Vec<_> = hit
            .periods
            .iter()
            .map(|(k, s)| {
                (
                    *k,
                    s.sales_ore,
                    s.refunds_ore,
                    s.fees_ore,
                    s.other_ore,
                    s.last,
                )
            })
            .collect();
        assert_eq!(
            sums,
            [
                ((2026, 6), 110_000, -10_000, -3_000, 0, day("2026-12-31")),
                ((2027, 1), 5_000, 0, 0, 500, day("2027-01-02")),
            ]
        );
    }

    #[test]
    fn the_english_vipps_report_reads_the_same() {
        let english = VIPPS
            .replace("MSN/Vippsnummer", "MSN/Vipps number")
            .replace("Bokføringsdato", "Booking date")
            .replace("Beløp,", "Amount,")
            .replace("Valuta", "Currency")
            .replace("Utbetalingsnummer", "Payout number")
            .replace("Belastning", "Capture")
            .replace("Refusjon", "Refund")
            .replace("Gebyrer fratrukket", "Fees retained")
            .replace("Utbetaling planlagt", "Payout scheduled");
        let text = "Utb. 2000001 Vippsnr 12345";
        assert_eq!(
            payout_for(english.as_bytes(), 97_000, text, BOOKED),
            payout_for(VIPPS.as_bytes(), 97_000, text, BOOKED)
        );
    }

    #[test]
    fn a_vipps_report_that_does_not_settle_the_line_is_refused() {
        let no =
            |file: &str, ore, text| payout_for(file.as_bytes(), ore, text, BOOKED).unwrap_err();
        assert!(no(VIPPS, 97_000, "Vipps").contains("flere utbetalinger"));
        assert!(no(VIPPS, 12_300, "").contains("ingen utbetaling"));
        // Another payout's number, though the amount is there.
        let other = no(VIPPS, 5_500, "Utb. 2000008 Vippsnr 12345");
        assert!(other.contains("ingen utbetaling"), "{other}");
        // Starts after the sale: the rows no longer make up the payout.
        let late: String = VIPPS
            .lines()
            .enumerate()
            .filter(|(i, _)| ![1, 2, 7, 8].contains(i))
            .map(|(_, l)| format!("{l}\n"))
            .collect();
        assert!(no(&late, 97_000, "").contains("forrige utbetaling"));
        // Equal numbers in another currency are not the same money.
        assert!(no(&VIPPS.replace("NOK", "DKK"), 5_500, "").contains("norske kroner"));
        assert!(no("Dato;Beløp\n", 1, "").contains("Kjenner ikke igjen"));
        assert!(no("PK\u{3}\u{4}", 1, "").contains("Excel"));
    }

    #[test]
    fn equal_stripe_payouts_are_told_apart_by_the_day_they_arrive() {
        let csv = "\
automatic_payout_id,automatic_payout_effective_at,created,currency,gross,fee,net,reporting_category
po_1,2026-10-05 00:59:32,2026-09-28 07:17:54,nok,4900.00,161.25,4738.75,charge
po_2,2026-10-08 01:03:57,2026-10-01 16:29:03,nok,4900.00,161.25,4738.75,charge
";
        let on = |d| payout_for(csv.as_bytes(), 473_875, "STRIPE", day(d).unwrap());
        assert_eq!(on("2026-10-05").unwrap().reference, "po_1");
        assert_eq!(on("2026-10-08").unwrap().reference, "po_2");
        // Neither was due that day, and the nearest one would be a guess.
        assert!(on("2026-10-09").unwrap_err().contains("flere utbetalinger"));
    }

    #[test]
    fn a_stripe_payout_is_the_rows_with_its_id() {
        let csv = "\
automatic_payout_id,automatic_payout_effective_at,balance_transaction_id,created,available_on,currency,gross,fee,net,reporting_category,description
po_1,2026-12-05 00:00:00,txn_1,2026-12-01 10:00:00,2026-12-04 00:00:00,nok,1000.00,16.00,984.00,charge,Ordre 1
po_1,2026-12-05 00:00:00,txn_2,2026-12-02 10:00:00,2026-12-04 00:00:00,nok,-200.00,0.00,-200.00,refund,Ordre 1
po_1,2026-12-05 00:00:00,txn_3,2026-12-02 11:00:00,2026-12-04 00:00:00,nok,-4.00,0.00,-4.00,fee,Radar
po_1,2026-12-05 00:00:00,txn_4,2026-12-03 11:00:00,2026-12-04 00:00:00,nok,-100.00,150.00,-250.00,dispute,Ordre 0
po_2,2026-12-06 00:00:00,txn_5,2026-12-04 11:00:00,2026-12-05 00:00:00,nok,500.00,9.50,490.50,charge,Ordre 2
";
        let hit = payout_for(csv.as_bytes(), 53_000, "STRIPE", BOOKED).unwrap();
        assert_eq!((hit.provider, hit.reference.as_str()), ("Stripe", "po_1"));
        assert_eq!(
            hit.total(),
            Sums {
                sales_ore: 100_000,
                refunds_ore: -20_000,
                fees_ore: -17_000,
                other_ore: -10_000,
                first: day("2026-12-01"),
                last: day("2026-12-03"),
            }
        );
    }
}
