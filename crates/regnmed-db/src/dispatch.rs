//! E-postutsendelse (docs/faktura.md, #32): assembles what a mail needs
//! from the database (recipient, subject, body, the stored PDF) and
//! keeps the insert-only utsendelseslogg. The queue publish itself
//! lives in regnmed-api — this crate stays NATS-free.

use anyhow::{Context, Result, bail};
use chrono::NaiveDate;
use regnmed_core::language::Language;
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::attachment::get_attachment;
use crate::settings::invoice_pdf_attachment_id;

#[derive(Debug)]
pub struct EmailPayload {
    pub to: String,
    pub subject: String,
    pub text: String,
    /// The company's own address — replies go there, never to regnmed.
    pub reply_to: Option<String>,
    /// The document to attach, when there is one. A salgsdokument mail
    /// always carries its PDF; an invitation (#66) carries nothing but
    /// words, so this is None there.
    pub attachment: Option<MailDocument>,
    pub invoice_id: Option<Uuid>,
    pub reminder_id: Option<Uuid>,
    pub invitation_id: Option<Uuid>,
}

#[derive(Debug)]
pub struct MailDocument {
    pub filename: String,
    pub pdf: Vec<u8>,
}

struct MailFacts {
    company_name: String,
    company_email: Option<String>,
    party_email: Option<String>,
    invoice_no: i64,
    due_date: NaiveDate,
    kid: String,
    /// Whether the KID may be given at all: without a KID agreement the
    /// payer's bank cannot accept it (#104).
    kid_agreement: bool,
    gross_ore: i64,
    remaining_ore: i64,
    is_credit_note: bool,
    /// A credit note exists for this invoice.
    credited: bool,
    /// The invoice's language (#92): the mail speaks it too.
    language: Language,
    /// The company's own paragraph (#93), above the sign-off.
    email_text: Option<String>,
}

async fn mail_facts(pool: &PgPool, company_id: Uuid, invoice_id: Uuid) -> Result<MailFacts> {
    let row = sqlx::query(
        "select c.name as company_name, c.email as company_email, c.kid_avtale, c.email_text,
                p.email as party_email, i.invoice_no, i.due_date, i.kid, i.language,
                (i.credits_invoice_id is not null) as is_credit_note,
                exists(select 1 from invoice k where k.credits_invoice_id = i.id) as credited,
                e.amount_ore as gross_ore, o.remaining_ore::bigint as remaining_ore
         from invoice i
         join company c on c.id = i.company_id
         join party p on p.id = i.party_id
         join entry e on e.id = i.receivable_entry_id
         join subledger_entry_open o on o.entry_id = e.id
         where i.id = $1 and i.company_id = $2",
    )
    .bind(invoice_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?
    .context("no such invoice")?;
    Ok(MailFacts {
        company_name: row.get("company_name"),
        company_email: row.get("company_email"),
        party_email: row.get("party_email"),
        invoice_no: row.get("invoice_no"),
        due_date: row.get("due_date"),
        kid: row.get("kid"),
        kid_agreement: row.get("kid_avtale"),
        gross_ore: row.get("gross_ore"),
        remaining_ore: row.get("remaining_ore"),
        is_credit_note: row.get("is_credit_note"),
        credited: row.get("credited"),
        language: Language::parse(row.get("language"))
            .context("invoice has an unknown language")?,
        email_text: row.get("email_text"),
    })
}

fn recipient(override_to: Option<&str>, party_email: &Option<String>) -> Result<String> {
    match override_to.map(str::trim).filter(|s| !s.is_empty()) {
        Some(to) => Ok(to.to_string()),
        None => party_email
            .clone()
            .filter(|e| !e.is_empty())
            .context("kunden mangler e-postadresse — sett den på parten eller oppgi en"),
    }
}

/// The invoice mail's body, in the invoice's language (#92).
fn invoice_mail_text(facts: &MailFacts) -> String {
    let lang = facts.language;
    let en = lang == Language::En;
    let pick = |nb: &'static str, english: &'static str| if en { english } else { nb };
    // "1234,50 kr" in bokmål, "NOK 1234.50" in English.
    let money = |ore: i64| {
        if en {
            format!("NOK {}", lang.amount(ore))
        } else {
            format!("{} kr", lang.amount(ore))
        }
    };
    let document = match (en, facts.is_credit_note) {
        (false, false) => "faktura",
        (false, true) => "kreditnota",
        (true, false) => "invoice",
        (true, true) => "credit note",
    };
    let mut text = if en {
        format!(
            "Hello,\n\nplease find attached {document} {} from {}.\n\nAmount:   {}\n",
            facts.invoice_no,
            facts.company_name,
            money(facts.gross_ore)
        )
    } else {
        format!(
            "Hei,\n\nvedlagt følger {document} {} fra {}.\n\nBeløp:   {}\n",
            facts.invoice_no,
            facts.company_name,
            money(facts.gross_ore)
        )
    };
    if !facts.is_credit_note {
        // A settled invoice still goes out (#223); asking for payment
        // would be a false instruction. A credit note also brings the
        // remainder to zero, so "settled" is not the same as "paid".
        if facts.remaining_ore <= 0 && facts.credited {
            text.push_str(pick(
                "\nFakturaen er kreditert, se kreditnotaen. Du trenger ikke å gjøre noe.\n",
                "\nThe invoice has been credited, see the credit note. No action is needed.\n",
            ));
        } else if facts.remaining_ore <= 0 {
            text.push_str(pick(
                "\nFakturaen er betalt. Du trenger ikke å gjøre noe.\n",
                "\nThe invoice has been paid. No action is needed.\n",
            ));
        } else {
            if facts.remaining_ore < facts.gross_ore {
                text.push_str(&format!(
                    "{}{}\n",
                    pick("Gjenstår: ", "Remaining: "),
                    money(facts.remaining_ore)
                ));
            }
            text.push_str(&format!(
                "{}{}\n",
                pick("Forfall: ", "Due date: "),
                facts.due_date
            ));
            // The same rule as the PDF (#104): a KID the bank cannot
            // accept is a false instruction, so without the agreement
            // the payer is told what to write instead.
            if facts.kid_agreement {
                text.push_str(&format!("KID:     {}\n", facts.kid));
            } else {
                text.push_str(&format!(
                    "{} {}\n",
                    pick(
                        "Merk betalingen med fakturanummer",
                        "Reference the payment with invoice number"
                    ),
                    facts.invoice_no
                ));
            }
        }
    }
    if let Some(own) = &facts.email_text {
        text.push_str(&format!("\n{own}\n"));
    }
    text.push_str(&format!(
        "\n{}\n{}\n",
        pick("Med vennlig hilsen", "Kind regards"),
        facts.company_name
    ));
    text
}

/// The invoice mail: the stored salgsdokument attached, a short body
/// with beløp/forfall/KID, replies to the company.
pub async fn invoice_email_payload(
    pool: &PgPool,
    company_id: Uuid,
    invoice_id: Uuid,
    override_to: Option<&str>,
) -> Result<EmailPayload> {
    let facts = mail_facts(pool, company_id, invoice_id).await?;
    let attachment_id = invoice_pdf_attachment_id(pool, company_id, invoice_id)
        .await?
        .context("fakturaen mangler PDF")?;
    let (meta, pdf) = get_attachment(pool, company_id, attachment_id).await?;

    let text = invoice_mail_text(&facts);
    let subject = match (facts.language, facts.is_credit_note) {
        (Language::Nb, false) => "Faktura",
        (Language::Nb, true) => "Kreditnota",
        (Language::En, false) => "Invoice",
        (Language::En, true) => "Credit note",
    };
    let subject = match facts.language {
        Language::Nb => format!("{subject} {} fra {}", facts.invoice_no, facts.company_name),
        Language::En => format!("{subject} {} from {}", facts.invoice_no, facts.company_name),
    };

    Ok(EmailPayload {
        to: recipient(override_to, &facts.party_email)?,
        subject,
        text,
        reply_to: facts.company_email.filter(|e| !e.is_empty()),
        attachment: Some(MailDocument {
            filename: meta.filename,
            pdf,
        }),
        invoice_id: Some(invoice_id),
        reminder_id: None,
        invitation_id: None,
    })
}

/// The purring mail: the stored text document rendered to PDF.
pub async fn reminder_email_payload(
    pool: &PgPool,
    company_id: Uuid,
    invoice_id: Uuid,
    reminder_id: Uuid,
    override_to: Option<&str>,
) -> Result<EmailPayload> {
    let facts = mail_facts(pool, company_id, invoice_id).await?;
    let row = sqlx::query(
        "select steg, document from invoice_reminder where id = $1 and invoice_id = $2",
    )
    .bind(reminder_id)
    .bind(invoice_id)
    .fetch_optional(pool)
    .await?
    .context("no such reminder")?;
    let step: String = row.get("steg");
    let document: String = row.get("document");
    let title = regnmed_core::reminders::Step::parse(&step)
        .context("ukjent steg")?
        .title_in(facts.language);
    let (subject, text) = match facts.language {
        Language::Nb => (
            format!(
                "{title} — faktura {} fra {}",
                facts.invoice_no, facts.company_name
            ),
            format!(
                "Hei,\n\nvedlagt følger {} for faktura {} fra {}.\n\nMed vennlig hilsen\n{}\n",
                title.to_lowercase(),
                facts.invoice_no,
                facts.company_name,
                facts.company_name
            ),
        ),
        Language::En => (
            format!(
                "{title} — invoice {} from {}",
                facts.invoice_no, facts.company_name
            ),
            format!(
                "Hello,\n\nplease find attached a {} for invoice {} from {}.\n\nKind regards\n{}\n",
                title.to_lowercase(),
                facts.invoice_no,
                facts.company_name,
                facts.company_name
            ),
        ),
    };

    Ok(EmailPayload {
        to: recipient(override_to, &facts.party_email)?,
        subject,
        text,
        reply_to: facts.company_email.filter(|e| !e.is_empty()),
        attachment: Some(MailDocument {
            filename: match facts.language {
                Language::Nb => format!("{step}-faktura-{}.pdf", facts.invoice_no),
                Language::En => format!(
                    "{}-invoice-{}.pdf",
                    title.to_lowercase().replace(' ', "-"),
                    facts.invoice_no
                ),
            },
            pdf: regnmed_core::fakturapdf::render_tekst_pdf(&document),
        }),
        invoice_id: Some(invoice_id),
        reminder_id: Some(reminder_id),
        invitation_id: None,
    })
}

/// The invitation mail (#66).
///
/// **Carries no secret.** The link goes to the portal's front page and
/// nothing else; redemption is still the address logging in through the
/// IdP, so a forwarded invitation grants the forwarder nothing. That is
/// what lets this mail be plain text with no token to leak.
///
/// `portal_base` is the public URL of the portal when one is configured;
/// without it the mail still explains itself and simply omits the link,
/// rather than printing a URL that goes nowhere.
pub async fn invitation_email_payload(
    pool: &PgPool,
    company_id: Uuid,
    invitation_id: Uuid,
    portal_base: Option<&str>,
) -> Result<EmailPayload> {
    let row = sqlx::query(
        "select i.epost, i.role, c.name as company_name, c.email as company_email,
                coalesce(p.name, p.oidc_sub) as invited_by
         from company_invitation i
         join company c on c.id = i.company_id
         join person p on p.id = i.invited_by
         where i.id = $1 and i.company_id = $2
           and i.accepted_at is null and i.revoked_at is null",
    )
    .bind(invitation_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?
    .context("ingen åpen invitasjon med den id-en")?;

    let email: String = row.get("epost");
    let role: String = row.get("role");
    let company_name: String = row.get("company_name");
    let company_email: Option<String> = row.get("company_email");
    let invited_by: String = row.get("invited_by");

    let mut text = format!(
        "Hei,\n\n{invited_by} har gitt deg tilgang til regnskapet til \
         {company_name} i regnmed, med rollen «{role}».\n\n"
    );
    match portal_base {
        Some(base) => text.push_str(&format!(
            "Logg inn her, så er tilgangen på plass:\n{}\n\n",
            base.trim_end_matches('/')
        )),
        None => text.push_str("Logg inn i regnmed, så er tilgangen på plass.\n\n"),
    }
    text.push_str(
        "Bruk denne e-postadressen når du logger inn — tilgangen henger på \
         adressen, ikke på denne meldingen, så det hjelper ingen å \
         videresende den.\n\nMed vennlig hilsen\n",
    );
    text.push_str(&company_name);
    text.push('\n');

    Ok(EmailPayload {
        to: email,
        subject: format!("Du har fått tilgang til {company_name} i regnmed"),
        text,
        reply_to: company_email.filter(|e| !e.is_empty()),
        attachment: None,
        invoice_id: None,
        reminder_id: None,
        invitation_id: Some(invitation_id),
    })
}

/// One row per send — the id IS the queue's Nats-Msg-Id, so the log row
/// and the (deduplicated) queue message are the same event.
#[allow(clippy::too_many_arguments)]
pub async fn log_dispatch(
    pool: &PgPool,
    id: Uuid,
    company_id: Uuid,
    invoice_id: Option<Uuid>,
    reminder_id: Option<Uuid>,
    invitation_id: Option<Uuid>,
    to_email: &str,
    subject: &str,
    sent_by: &str,
) -> Result<()> {
    if invoice_id.is_none() && reminder_id.is_none() && invitation_id.is_none() {
        bail!("utsendelse must reference an invoice, a reminder or an invitation");
    }
    sqlx::query(
        "insert into utsendelse
             (id, company_id, invoice_id, reminder_id, invitation_id, to_email, subject, sent_by)
         values ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(company_id)
    .bind(invoice_id)
    .bind(reminder_id)
    .bind(invitation_id)
    .bind(to_email)
    .bind(subject)
    .bind(sent_by)
    .execute(pool)
    .await?;
    Ok(())
}

/// Whether this send is already in the log.
pub async fn dispatch_exists(pool: &PgPool, id: Uuid) -> Result<bool> {
    Ok(
        sqlx::query_scalar("select exists(select 1 from utsendelse where id = $1)")
            .bind(id)
            .fetch_one(pool)
            .await?,
    )
}

#[derive(Debug)]
pub struct DispatchRow {
    pub id: Uuid,
    pub reminder_id: Option<Uuid>,
    pub channel: String,
    /// The e-mail address or Peppol participant, per channel.
    pub to: String,
    pub subject: String,
    pub sent_by: String,
    pub sent_at: chrono::DateTime<chrono::Utc>,
}

pub async fn list_dispatches(
    pool: &PgPool,
    company_id: Uuid,
    invoice_id: Uuid,
) -> Result<Vec<DispatchRow>> {
    let rows = sqlx::query(
        "select id, reminder_id, channel,
                coalesce(to_email, peppol_receiver) as recipient,
                subject, sent_by, created_at
         from utsendelse where company_id = $1 and invoice_id = $2
         order by created_at",
    )
    .bind(company_id)
    .bind(invoice_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .map(|r| DispatchRow {
            id: r.get("id"),
            reminder_id: r.get("reminder_id"),
            channel: r.get("channel"),
            to: r.get("recipient"),
            subject: r.get("subject"),
            sent_by: r.get("sent_by"),
            sent_at: r.get("created_at"),
        })
        .collect())
}
