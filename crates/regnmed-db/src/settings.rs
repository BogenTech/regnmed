//! Company kontaktinfo for salgsdokumenter (migration 0019, issue #32):
//! address, kontonummer and selskapsform — editable master data used by
//! the invoice PDF; never part of any hash (the stored PDF is the
//! evidence of what a document said when it was issued).

use anyhow::{Result, ensure};
use chrono::NaiveDate;
use sqlx::{PgPool, Row};
use uuid::Uuid;

/// The company's registrations as they stood on a given date
/// (migration 0056, #81). Both flags govern påtegninger on the
/// salgsdokument under bokføringsforskriften §5-1-2 and are STORED,
/// never derived from the document being rendered.
#[derive(Debug, Clone, Copy, Default)]
pub struct Registrering {
    pub vat_registered: bool,
    pub business_registered: bool,
}

/// Registration status in force on `dato` — newest row at or before it.
///
/// No row at all yields `false`/`false`: we do not claim a registration
/// we hold no evidence for. Every company gets a row from migration
/// 0056, so this is the case of a company created outside the normal
/// paths (tests, fixtures).
pub async fn registrering_on<'e>(
    executor: impl sqlx::PgExecutor<'e>,
    company_id: Uuid,
    date: NaiveDate,
) -> Result<Registrering> {
    let row = sqlx::query(
        "select mva_registrert, foretaksregistrert from company_registrering
         where company_id = $1 and valid_from <= $2
         order by valid_from desc limit 1",
    )
    .bind(company_id)
    .bind(date)
    .fetch_optional(executor)
    .await?;
    Ok(row.map_or(Registrering::default(), |r| Registrering {
        vat_registered: r.get("mva_registrert"),
        business_registered: r.get("foretaksregistrert"),
    }))
}

/// SAF-T codes that assert nothing inside the VAT system: no treatment
/// on the purchase side, turnover outside the act, no treatment on the
/// income side. These are what an unregistered company's lines carry —
/// `abonnement::utgaende_mva` picks `7` for exactly that reason — so
/// they are the only codes the guard below lets through.
///
/// Code `5` is deliberately NOT here. It is zero-rated too, but it
/// means a REGISTERED seller's exempt sale (mval. kap. 6), which is a
/// claim an unregistered company cannot make even at rate 0: the
/// hovedbok and the SAF-T would say something untrue about what
/// happened.
const OUTSIDE_VAT: [&str; 3] = ["0", "6", "7"];

/// Whether this code requires the company to be mva-registered.
pub fn requires_vat_registration(code: &str) -> bool {
    !OUTSIDE_VAT.contains(&code)
}

/// Refuses a VAT code the company has no right to use on `dato`.
///
/// Output VAT may only be charged by a registered seller (mval. §15-11
/// second paragraph) and input VAT only deducted by one (§8-1). A code
/// on a document from an unregistered company is therefore an error,
/// never a silent zero: the amounts the user asked for and the amounts
/// posted would differ without anyone being told.
///
/// Dated on the DOCUMENT, never today — a company that registers
/// mid-year must leave its earlier documents as they were, the same
/// rule the påtegning follows (#81).
///
/// Callers that DERIVE a code instead of taking one from a person use
/// code 7 and rate 0 rather than this guard; see
/// `abonnement::utgaende_mva`.
pub async fn require_vat_registered(
    pool: &PgPool,
    company_id: Uuid,
    date: NaiveDate,
) -> Result<()> {
    let reg = registrering_on(pool, company_id, date).await?;
    ensure!(
        reg.vat_registered,
        "selskapet var ikke mva-registrert {date} og kan ikke bruke mva-koder — \
         fjern mva-koden, eller oppdater registreringsstatusen under \
         firmaopplysninger hvis selskapet faktisk er registrert"
    );
    Ok(())
}

/// Records a registration observation. Insert-only: a correction is a
/// NEW row with a later date. Re-recording the same status for a date is a
/// no-op; a different status for a date that already has one is refused.
pub async fn record_registrering(
    pool: &PgPool,
    company_id: Uuid,
    valid_from: NaiveDate,
    reg: Registrering,
    source: &str,
    note: Option<&str>,
    recorded_by: &str,
) -> Result<()> {
    ensure!(
        matches!(source, "brreg" | "manuell" | "migrert"),
        "ukjent kilde «{source}»"
    );
    let inserted = sqlx::query(
        "insert into company_registrering
             (id, company_id, valid_from, mva_registrert, foretaksregistrert,
              kilde, notat, recorded_by)
         values ($1, $2, $3, $4, $5, $6, $7, $8)
         on conflict (company_id, valid_from) do nothing",
    )
    .bind(Uuid::now_v7())
    .bind(company_id)
    .bind(valid_from)
    .bind(reg.vat_registered)
    .bind(reg.business_registered)
    .bind(source)
    .bind(note)
    .bind(recorded_by)
    .execute(pool)
    .await?;
    // The table is insert-only with one row per date. Recording the same
    // status again is harmless; a DIFFERENT status for a date that already
    // has one would be silently dropped, so it is refused instead.
    if inserted.rows_affected() == 0 {
        let (vat, business): (bool, bool) = sqlx::query_as(
            "select mva_registrert, foretaksregistrert from company_registrering
             where company_id = $1 and valid_from = $2",
        )
        .bind(company_id)
        .bind(valid_from)
        .fetch_one(pool)
        .await?;
        ensure!(
            vat == reg.vat_registered && business == reg.business_registered,
            "Det finnes alt en registrering som gjelder fra {}, og den kan ikke endres. \
             Velg en senere fra-dato for den nye statusen.",
            valid_from.format("%d.%m.%Y")
        );
    }
    Ok(())
}

/// The recorded history, newest first — the audit trail behind a
/// påtegning on an old salgsdokument.
pub async fn registrering_history(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Vec<(NaiveDate, Registrering, String, Option<String>)>> {
    let rows = sqlx::query(
        "select valid_from, mva_registrert, foretaksregistrert, kilde, notat
         from company_registrering where company_id = $1
         order by valid_from desc",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| {
            (
                r.get("valid_from"),
                Registrering {
                    vat_registered: r.get("mva_registrert"),
                    business_registered: r.get("foretaksregistrert"),
                },
                r.get("kilde"),
                r.get("notat"),
            )
        })
        .collect())
}

#[derive(Debug)]
pub struct CompanySettings {
    pub name: String,
    pub orgnumber: String,
    pub address: Option<String>,
    pub bank_account: Option<String>,
    pub org_form: Option<String>,
    /// Reply-to for utsendelser — the company's address, never regnmed's.
    pub email: Option<String>,
    /// `arbeidsgiverTlf` in the inntektsmelding to Nav (#184).
    pub phone: Option<String>,
    /// Has the company a KID/OCR agreement with its bank? Governs
    /// whether a KID is printed at all (#104).
    pub kid_agreement: bool,
    /// KID length from the agreement (None = regnmed's default, 9).
    pub kid_length: Option<i16>,
    /// `mod10` or `mod11`.
    pub kid_check: String,
    /// The largest difference a subledger match may close (#91), in øre.
    pub match_difference_limit_ore: i64,
    /// Document settings (#93): suggestions the portal fills into the
    /// forms, never values that override what a user wrote.
    pub invoice_due_days: i32,
    pub invoice_text: Option<String>,
    pub quote_text: Option<String>,
    /// Added to every invoice e-mail above the sign-off.
    pub email_text: Option<String>,
    pub has_logo: bool,
}

pub async fn company_settings(pool: &PgPool, company_id: Uuid) -> Result<CompanySettings> {
    let row = sqlx::query(
        "select name, orgnr, address, bank_account, orgform, email, phone, kid_avtale,
                kid_length, kid_check, match_difference_limit_ore, invoice_due_days,
                invoice_text, quote_text, email_text,
                exists (select 1 from company_logo l where l.company_id = company.id) as has_logo
         from company where id = $1",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await?;
    Ok(CompanySettings {
        name: row.get("name"),
        orgnumber: row.get("orgnr"),
        address: row.get("address"),
        bank_account: row.get("bank_account"),
        org_form: row.get("orgform"),
        email: row.get("email"),
        phone: row.get("phone"),
        kid_agreement: row.get("kid_avtale"),
        kid_length: row.get("kid_length"),
        kid_check: row.get("kid_check"),
        match_difference_limit_ore: row.get("match_difference_limit_ore"),
        invoice_due_days: row.get("invoice_due_days"),
        invoice_text: row.get("invoice_text"),
        quote_text: row.get("quote_text"),
        email_text: row.get("email_text"),
        has_logo: row.get("has_logo"),
    })
}

/// The document texts (#93): `Some` sets a text, an empty one clears it,
/// `None` leaves it alone.
#[derive(Debug, Default)]
pub struct DocumentSettings<'a> {
    pub invoice_due_days: Option<i32>,
    pub invoice_text: Option<&'a str>,
    pub quote_text: Option<&'a str>,
    pub email_text: Option<&'a str>,
}

/// The longest document text: about a third of a page at 9 pt.
pub const MAX_DOCUMENT_TEXT: usize = 2000;

/// Checks a free text for a document; `None` for an empty one.
pub fn document_text(text: Option<&str>) -> Result<Option<String>> {
    let text = text.map(str::trim).filter(|t| !t.is_empty());
    if let Some(t) = text {
        ensure!(
            t.chars().count() <= MAX_DOCUMENT_TEXT,
            "Teksten kan være høyst {MAX_DOCUMENT_TEXT} tegn."
        );
    }
    Ok(text.map(str::to_string))
}

/// Checks every value before anything is written, so the caller can
/// refuse a request before saving the rest of it.
pub fn check_document_settings(settings: &DocumentSettings<'_>) -> Result<()> {
    if let Some(days) = settings.invoice_due_days {
        ensure!(
            (0..=365).contains(&days),
            "Forfall må være mellom 0 og 365 dager."
        );
    }
    for text in [
        settings.invoice_text,
        settings.quote_text,
        settings.email_text,
    ] {
        document_text(text)?;
    }
    Ok(())
}

pub async fn update_document_settings(
    pool: &PgPool,
    company_id: Uuid,
    settings: &DocumentSettings<'_>,
) -> Result<()> {
    check_document_settings(settings)?;
    let texts = [
        settings.invoice_text,
        settings.quote_text,
        settings.email_text,
    ]
    .map(|t| t.map(|t| document_text(Some(t))).transpose());
    let [invoice, quote, email] = texts;
    let (invoice, quote, email) = (invoice?, quote?, email?);
    let updated = sqlx::query(
        "update company set
             invoice_due_days = coalesce($2, invoice_due_days),
             invoice_text = case when $3 then $4 else invoice_text end,
             quote_text = case when $5 then $6 else quote_text end,
             email_text = case when $7 then $8 else email_text end
         where id = $1",
    )
    .bind(company_id)
    .bind(settings.invoice_due_days)
    .bind(invoice.is_some())
    .bind(invoice.flatten())
    .bind(quote.is_some())
    .bind(quote.flatten())
    .bind(email.is_some())
    .bind(email.flatten())
    .execute(pool)
    .await?;
    ensure!(updated.rows_affected() == 1, "no such company");
    Ok(())
}

/// Stores the company's logo (#93), replacing any earlier one. The image
/// is prepared for the PDF writer here, once; a file it cannot embed is
/// refused now, not when the first invoice is issued.
pub async fn set_company_logo(
    pool: &PgPool,
    company_id: Uuid,
    content: &[u8],
    updated_by: &str,
) -> Result<()> {
    let image = regnmed_core::image::prepare(content).map_err(anyhow::Error::msg)?;
    let content_type = match image.filter {
        regnmed_core::pdf::ImageFilter::Dct => "image/jpeg",
        regnmed_core::pdf::ImageFilter::Flate => "image/png",
    };
    sqlx::query(
        "insert into company_logo (company_id, content, content_type, sha256, width, height,
                                   components, filter, pdf_data, updated_by)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
         on conflict (company_id) do update set
             content = excluded.content, content_type = excluded.content_type,
             sha256 = excluded.sha256, width = excluded.width, height = excluded.height,
             components = excluded.components, filter = excluded.filter,
             pdf_data = excluded.pdf_data, updated_by = excluded.updated_by,
             updated_at = now()",
    )
    .bind(company_id)
    .bind(content)
    .bind(content_type)
    .bind(hex::encode(regnmed_core::hash::sha256(content)))
    .bind(image.width as i32)
    .bind(image.height as i32)
    .bind(image.components as i16)
    .bind(image.filter.as_str())
    .bind(&image.data)
    .bind(updated_by)
    .execute(pool)
    .await?;
    Ok(())
}

/// The uploaded logo as it came: (content type, bytes).
pub async fn company_logo(pool: &PgPool, company_id: Uuid) -> Result<Option<(String, Vec<u8>)>> {
    Ok(
        sqlx::query("select content_type, content from company_logo where company_id = $1")
            .bind(company_id)
            .fetch_optional(pool)
            .await?
            .map(|r| (r.get("content_type"), r.get("content"))),
    )
}

pub async fn delete_company_logo(pool: &PgPool, company_id: Uuid) -> Result<bool> {
    Ok(
        sqlx::query("delete from company_logo where company_id = $1")
            .bind(company_id)
            .execute(pool)
            .await?
            .rows_affected()
            == 1,
    )
}

/// The logo in the form the PDF writer embeds, for a document being
/// rendered.
pub async fn logo_image(
    conn: &mut sqlx::PgConnection,
    company_id: Uuid,
) -> Result<Option<regnmed_core::pdf::Image>> {
    let Some(row) = sqlx::query(
        "select width, height, components, filter, pdf_data from company_logo
         where company_id = $1",
    )
    .bind(company_id)
    .fetch_optional(&mut *conn)
    .await?
    else {
        return Ok(None);
    };
    Ok(Some(regnmed_core::pdf::Image {
        width: row.get::<i32, _>("width") as u32,
        height: row.get::<i32, _>("height") as u32,
        components: row.get::<i16, _>("components") as u8,
        filter: regnmed_core::pdf::ImageFilter::from_name(row.get("filter"))
            .ok_or_else(|| anyhow::anyhow!("unknown logo filter"))?,
        data: row.get("pdf_data"),
    }))
}

/// The ceiling on match_difference_limit_ore; the same as the CHECK in
/// migration 0127.
pub const MAX_MATCH_DIFFERENCE_ORE: i64 = 100_000;

/// The largest difference a subledger match may close (#91). 0 turns
/// closing with a difference off.
pub async fn set_match_difference_limit(
    pool: &PgPool,
    company_id: Uuid,
    limit_ore: i64,
) -> Result<()> {
    ensure!(
        (0..=MAX_MATCH_DIFFERENCE_ORE).contains(&limit_ore),
        "Grensen må være mellom 0 og 1 000 kr. Et større avvik er et tap på krav, ikke et øreavvik."
    );
    let updated = sqlx::query("update company set match_difference_limit_ore = $2 where id = $1")
        .bind(company_id)
        .bind(limit_ore)
        .execute(pool)
        .await?;
    ensure!(updated.rows_affected() == 1, "no such company");
    Ok(())
}

/// Updates only the fields passed as Some; empty strings clear a field.
///
/// A KID agreement belongs to ONE bank account, so changing the account
/// turns `kid_avtale` off unless the same call states it again.
pub async fn update_company_settings(
    pool: &PgPool,
    company_id: Uuid,
    address: Option<&str>,
    bank_account: Option<&str>,
    org_form: Option<&str>,
    email: Option<&str>,
    kid_agreement: Option<bool>,
) -> Result<()> {
    if let Some(email) = email {
        let email = email.trim();
        ensure!(
            email.is_empty() || email.contains('@'),
            "Ugyldig e-postadresse."
        );
    }
    // Printed on every invoice and reminder as where to pay, so a typo
    // here sends customers' money nowhere. Kept as typed when valid.
    if let Some(account) = bank_account.map(str::trim).filter(|s| !s.is_empty()) {
        ensure!(
            regnmed_core::pain001::is_valid_account_number(account),
            "Kontonummeret er ugyldig. Det skal ha 11 siffer med riktig kontrollsiffer."
        );
    }
    fn clear(v: Option<&str>) -> Option<&str> {
        v.map(str::trim).filter(|s| !s.is_empty())
    }
    let updated = sqlx::query(
        "update company set
             address = case when $2 then $3 else address end,
             kid_avtale = case
                 when $10::boolean is not null then $10
                 when $4 and regexp_replace(coalesce($5, ''), '[^0-9]', '', 'g')
                     <> regexp_replace(coalesce(bank_account, ''), '[^0-9]', '', 'g') then false
                 else kid_avtale end,
             bank_account = case when $4 then $5 else bank_account end,
             orgform = case when $6 then $7 else orgform end,
             email = case when $8 then $9 else email end
         where id = $1",
    )
    .bind(company_id)
    .bind(address.is_some())
    .bind(clear(address))
    .bind(bank_account.is_some())
    .bind(clear(bank_account))
    .bind(org_form.is_some())
    .bind(clear(org_form))
    .bind(email.is_some())
    .bind(clear(email))
    .bind(kid_agreement)
    .execute(pool)
    .await?;
    ensure!(updated.rows_affected() == 1, "no such company");
    // The form decides who owns the equity: a sole proprietor takes
    // money out of it instead of drawing a salary (#97).
    use regnmed_core::owner_equity as enk;
    if clear(org_form) == Some(enk::ORG_FORM) {
        for (number, name) in [
            enk::EQUITY_ACCOUNT,
            enk::WITHDRAWAL_ACCOUNT,
            enk::DEPOSIT_ACCOUNT,
        ] {
            crate::ensure_account(pool, company_id, number, name).await?;
        }
    }
    Ok(())
}

/// Checks a KID layout before anything is written: `length` 4–25 (0 =
/// back to the default) and `check` `mod10`/`mod11`, and that the NEXT
/// invoice number still fits the length — otherwise the company would
/// learn it only when an invoice is refused. Call it before any other
/// settings change in the same request, so a refusal saves nothing.
pub async fn check_kid_format(
    pool: &PgPool,
    company_id: Uuid,
    length: Option<i16>,
    check: Option<&str>,
) -> Result<()> {
    if let Some(check) = check {
        ensure!(
            check == "mod10" || check == "mod11",
            "Kontrollsiffermetoden må være mod10 eller mod11."
        );
    }
    let Some(length) = length.filter(|l| *l != 0) else {
        return Ok(());
    };
    ensure!(
        (4..=25).contains(&length),
        "KID-lengden må være mellom 4 og 25 tegn."
    );
    let last: Option<i64> =
        sqlx::query_scalar("select last_number from invoice_counter where company_id = $1")
            .bind(company_id)
            .fetch_optional(pool)
            .await?;
    let next = last.unwrap_or(0) + 1;
    let fits = regnmed_core::invoice::invoice_kid(
        next,
        regnmed_core::invoice::KidFormat {
            length: Some(length as u8),
            mod11: false,
        },
    )
    .is_some();
    ensure!(
        fits,
        "Neste fakturanummer ({next}) får ikke plass i en KID på {length} tegn. \
         Avtal en lengre KID med banken."
    );
    Ok(())
}

/// The KID layout the bank agreement prescribes (#104 follow-up), checked
/// by [`check_kid_format`]; None leaves a field as is. Only invoices
/// issued afterwards follow it — an issued KID never moves.
pub async fn set_kid_format(
    pool: &PgPool,
    company_id: Uuid,
    length: Option<i16>,
    check: Option<&str>,
) -> Result<()> {
    check_kid_format(pool, company_id, length, check).await?;
    let updated = sqlx::query(
        "update company set
             kid_length = case when $2::smallint is null then kid_length else nullif($2, 0) end,
             kid_check = coalesce($3, kid_check)
         where id = $1",
    )
    .bind(company_id)
    .bind(length)
    .bind(check)
    .execute(pool)
    .await?;
    ensure!(updated.rows_affected() == 1, "no such company");
    Ok(())
}

/// Party kontaktinfo (address for the PDF, e-mail for utsendelse,
/// kontonummer for remittering — validated MOD11 before storage).
/// The checks update_party_contact applies, callable BEFORE a party is
/// created so a bad e-mail or account number cannot leave a half-made
/// customer behind. Returns the normalized account number.
pub fn validate_party_contact(
    email: Option<&str>,
    bank_account: Option<&str>,
) -> Result<Option<String>> {
    if let Some(email) = email {
        let email = email.trim();
        ensure!(
            email.is_empty() || email.contains('@'),
            "ugyldig e-postadresse"
        );
    }
    match bank_account.map(str::trim).filter(|s| !s.is_empty()) {
        Some(account) => {
            let normalized = regnmed_core::pain001::normalize_account_number(account);
            ensure!(
                regnmed_core::pain001::is_valid_account_number(&normalized),
                "ugyldig kontonummer (11 siffer, MOD11)"
            );
            Ok(Some(normalized))
        }
        None => Ok(None),
    }
}

pub async fn update_party_contact(
    pool: &PgPool,
    company_id: Uuid,
    party_id: Uuid,
    address: Option<&str>,
    email: Option<&str>,
    bank_account: Option<&str>,
) -> Result<()> {
    update_party_contact_with_reference(
        pool,
        company_id,
        party_id,
        address,
        email,
        bank_account,
        None,
        None,
        None,
    )
    .await
}

/// The longest "Deres referanse" we accept (#221). EN 16931 sets no
/// limit, but the reference is printed on one line of the stored PDF and
/// is what a buyer's system matches on; this is room for an order number
/// or a department and a name, not a paragraph.
pub const BUYER_REFERENCE_MAX_CHARS: usize = 70;

/// Trims a buyer reference; empty means none. Refuses one that is too
/// long rather than cutting it, since a cut reference routes nowhere.
pub fn normalize_buyer_reference(reference: Option<&str>) -> Result<Option<String>> {
    let Some(reference) = reference.map(str::trim).filter(|r| !r.is_empty()) else {
        return Ok(None);
    };
    ensure!(
        reference.chars().count() <= BUYER_REFERENCE_MAX_CHARS,
        "«Deres referanse» kan ha høyst {BUYER_REFERENCE_MAX_CHARS} tegn"
    );
    Ok(Some(reference.to_string()))
}

/// As [`update_party_contact`], plus the customer's standing reference
/// ("Deres referanse", #221; `Some("")` clears it). ONE statement, so a
/// refused reference leaves the address, e-mail and account untouched
/// too -- the account number is what the payment run pays to. The
/// customer's document language (#92) and standing discount (#94) ride
/// in the same statement.
#[allow(clippy::too_many_arguments)]
pub async fn update_party_contact_with_reference(
    pool: &PgPool,
    company_id: Uuid,
    party_id: Uuid,
    address: Option<&str>,
    email: Option<&str>,
    bank_account: Option<&str>,
    buyer_reference: Option<&str>,
    language: Option<regnmed_core::language::Language>,
    default_discount_bp: Option<i64>,
) -> Result<()> {
    let customer_only =
        buyer_reference.is_some() || language.is_some() || default_discount_bp.is_some();
    ensure!(
        default_discount_bp.is_none_or(|bp| (0..=10_000).contains(&bp)),
        "Standardrabatten må være mellom 0 og 100 %"
    );
    let normalized_account = validate_party_contact(email, bank_account)?;
    let reference = normalize_buyer_reference(buyer_reference)?;
    fn clear(v: Option<&str>) -> Option<&str> {
        v.map(str::trim).filter(|s| !s.is_empty())
    }
    let updated = sqlx::query(
        "update party set
             address = case when $3 then $4 else address end,
             email = case when $5 then $6 else email end,
             bank_account = case when $7 then $8 else bank_account end,
             buyer_reference = case when $9 then $10 else buyer_reference end,
             language = coalesce($12, language),
             default_discount_bp = coalesce($13, default_discount_bp)
         where id = $1 and company_id = $2 and (not $11 or kind = 'kunde')",
    )
    .bind(party_id)
    .bind(company_id)
    .bind(address.is_some())
    .bind(clear(address))
    .bind(email.is_some())
    .bind(clear(email))
    .bind(bank_account.is_some())
    .bind(normalized_account)
    .bind(buyer_reference.is_some())
    .bind(reference)
    .bind(customer_only)
    .bind(language.map(|l| l.code()))
    .bind(default_discount_bp)
    .execute(pool)
    .await?;
    ensure!(
        updated.rows_affected() == 1,
        if customer_only {
            "no such customer (only a customer has a «Deres referanse», a document language or a standing discount)"
        } else {
            "no such party"
        }
    );
    Ok(())
}

/// The invoice's stored PDF (the attachment written at issue time).
pub async fn invoice_pdf_attachment_id(
    pool: &PgPool,
    company_id: Uuid,
    invoice_id: Uuid,
) -> Result<Option<Uuid>> {
    issued_attachment_id(pool, company_id, invoice_id, "application/pdf").await
}

/// A document of `content_type` written by the issuing transaction itself.
/// `created_at` is the transaction's timestamp on both rows, so a file a
/// user later attaches to the same voucher can never stand in for the
/// invoice's own PDF or EHF.
pub async fn issued_attachment_id(
    pool: &PgPool,
    company_id: Uuid,
    invoice_id: Uuid,
    content_type: &str,
) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar(
        "select a.id from attachment a
         join invoice i on i.voucher_id = a.voucher_id
         where i.id = $1 and i.company_id = $2 and a.content_type = $3
           and a.created_at = i.created_at
         order by a.created_at limit 1",
    )
    .bind(invoice_id)
    .bind(company_id)
    .bind(content_type)
    .fetch_optional(pool)
    .await?)
}
