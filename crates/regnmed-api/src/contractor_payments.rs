//! Payments to self-employed people without a fixed place of business
//! (third-party report, formerly RF-1321; docs/selvstendig.md, #363).
//!
//! - GET  /companies/{id}/parties/{pid}/self-employed            the judgement and its history (RESKONTRO_LES)
//! - POST /companies/{id}/parties/{pid}/self-employed            record a judgement (RESKONTRO_SKRIV)
//! - GET  /companies/{id}/reports/selvstendig?year=              the report (RESKONTRO_LES); `format=fil` the file
//! - GET  /companies/{id}/reports/selvstendig/submissions?year=  deliveries (RESKONTRO_LES)
//! - POST /companies/{id}/reports/selvstendig/submissions?year=  file with Skatteetaten (RESKONTRO_SKRIV)
//! - POST …/submissions/{sid}/outcome                            fetch Skatteetaten's answer (RESKONTRO_LES)
//! - GET  …/submissions/{sid}/documents/{nr}                     Skatteetaten's feedback document nr (RESKONTRO_LES)
//! - GET  …/submissions/{sid}/deviations                        why it was rejected, from the feedback XML (RESKONTRO_LES)
//! - GET  …/submissions/{sid}/copies                             the recipients' copies (RESKONTRO_LES)
//! - GET  …/submissions/{sid}/copies/{nr}                        one copy as PDF (RESKONTRO_LES)
//! - POST …/submissions/{sid}/copies/{nr}/send                   e-mail it to the supplier (RESKONTRO_SKRIV)
//!
//! The file carries fødselsnumre, like the RF-1086 file behind the share
//! register's read right; the preview never does (birth date only), and
//! a copy carries only its own recipient's.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::response::Response;
use regnmed_core::contractor_payments::RecipientId;
use regnmed_db::contractor_payments as db;
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::access::{Right, require};
use crate::auth::{ApiError, AuthPerson};
use crate::herding::{Vis, file_response};
use crate::mailq::{OutboundMail, publish};

fn birth_date(nin: &Option<String>) -> serde_json::Value {
    json!(
        nin.as_deref()
            .and_then(regnmed_core::nin::birth_date)
            .map(|d| d.to_string())
    )
}

/// Whether the stored number is a D-nummer, so the portal can name it
/// right without ever seeing the number.
fn d_number(nin: &Option<String>) -> bool {
    nin.as_deref().is_some_and(regnmed_core::nin::is_dnumber)
}

fn line_json(l: &db::Line) -> serde_json::Value {
    json!({
        "party_id": l.party_id,
        "nummer": l.party_no,
        "navn": l.name,
        "orgnr": l.orgnumber,
        "fodselsdato": birth_date(&l.nin),
        "d_nummer": d_number(&l.nin),
        "fakturert_ore": l.invoiced_ore,
        "rapporteres_kr": regnmed_core::contractor_payments::kroner(l.invoiced_ore),
    })
}

pub async fn assessment(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, party_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::SubledgerRead).await?;
    let history = db::assessments(&state.pool, company_id, party_id)
        .await
        .map_err(ApiError::domain)?;
    let json = |a: &db::Assessment| {
        json!({
            "selvstendig": a.self_employed,
            "fodselsdato": birth_date(&a.nin),
            "har_fodselsnummer": a.nin.is_some(),
            "d_nummer": d_number(&a.nin),
            "vurdert_av": a.decided_by,
            "vurdert": a.created_at,
        })
    };
    Ok(Json(json!({
        "gjeldende": history.first().map(json),
        "historikk": history.iter().map(json).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct AssessRequest {
    #[serde(rename = "selvstendig")]
    self_employed: bool,
    #[serde(default, rename = "fodselsnummer")]
    nin: Option<String>,
}

pub async fn assess(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, party_id)): Path<(Uuid, Uuid)>,
    Json(r): Json<AssessRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::SubledgerWrite).await?;
    db::assess(
        &state.pool,
        company_id,
        party_id,
        r.self_employed,
        r.nin.as_deref(),
        person.display(),
    )
    .await
    .map_err(ApiError::domain)?;
    assessment(State(state), person, Path((company_id, party_id))).await
}

#[derive(Deserialize)]
pub struct YearQuery {
    year: i32,
    /// `fil`: the JSON to file, as `{filnavn, dokument}`.
    format: Option<String>,
}

pub async fn report(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(q): Query<YearQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::SubledgerRead).await?;
    if q.format.as_deref() == Some("fil") {
        // A fresh reference per download: each file filed by hand is its
        // own delivery, stored so its recipients' copies match it.
        let doc = db::download(&state.pool, company_id, q.year, person.display())
            .await
            .map_err(ApiError::domain)?;
        return Ok(Json(json!({
            "filnavn": format!("betalinger-selvstendig-{}.json", q.year),
            "dokument": doc,
        })));
    }
    let r = db::report(&state.pool, company_id, q.year)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({
        "inntektsar": r.income_year,
        "mottakere": r.recipients.iter().map(line_json).collect::<Vec<_>>(),
        "sum_kr": r.recipients.iter()
            .map(|l| regnmed_core::contractor_payments::kroner(l.invoiced_ore))
            .sum::<i64>(),
        "trekkes_tilbake": r.withdrawn.iter()
            .filter(|w| !w.already_zero)
            .map(|w| &w.name)
            .collect::<Vec<_>>(),
        "ikke_vurdert": r.unassessed.iter().map(line_json).collect::<Vec<_>>(),
        "hindringer": r.hindrances,
        "leverbar": r.hindrances.is_empty(),
    })))
}

fn rail(state: &AppState) -> Result<std::sync::Arc<db::Rail>, ApiError> {
    state.contractor_payments.clone().ok_or_else(|| {
        ApiError::BadRequest(
            "innsending av oppgaven over betalinger til selvstendig næringsdrivende er ikke \
             satt opp på denne serveren (Maskinporten)"
                .into(),
        )
    })
}

pub async fn list_submissions(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(q): Query<YearQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::SubledgerRead).await?;
    let rows = db::submissions(&state.pool, company_id, q.year)
        .await
        .map_err(ApiError::domain)?;
    Ok(Json(json!({
        "innsending_mulig": state.contractor_payments.is_some(),
        "innsendinger": rows,
    })))
}

pub async fn submit(
    State(state): State<AppState>,
    person: AuthPerson,
    Path(company_id): Path<Uuid>,
    Query(q): Query<YearQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::SubledgerWrite).await?;
    person.refuse_support()?;
    let rail = rail(&state)?;
    crate::terms::require_accepted(&state, company_id).await?;
    let s = db::submit(
        &state.pool,
        company_id,
        &rail,
        q.year,
        person.display(),
        regnmed_db::altinn_agent::Acting::Person(person.person_id),
    )
    .await
    .map_err(ApiError::domain)?;
    Ok(Json(json!(s)))
}

pub async fn outcome(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, submission_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::SubledgerRead).await?;
    let rail = rail(&state)?;
    let found = db::fetch_outcome(
        &state.pool,
        company_id,
        &rail,
        submission_id,
        person.display(),
        regnmed_db::altinn_agent::Acting::Person(person.person_id),
    )
    .await
    .map_err(|e| ApiError::domain(e.context("kunne ikke hente svaret")))?;
    if !found {
        return Err(ApiError::NotFound);
    }
    Ok(Json(json!({ "ok": true })))
}

/// One of Skatteetaten's feedback documents (tilbakemelding PDF/XML),
/// fetched through the API with the filing's own system user: the
/// Dialogporten link is to Skatteetaten's web, which a machine cannot open
/// and a customer should not need to.
pub async fn document(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, submission_id, index)): Path<(Uuid, Uuid, usize)>,
) -> Result<Response, ApiError> {
    require(&state, person.person_id, company_id, Right::SubledgerRead).await?;
    let rail = rail(&state)?;
    let (name, doc) = db::feedback_document(
        &state.pool,
        company_id,
        &rail,
        submission_id,
        index,
        regnmed_db::altinn_agent::Acting::Person(person.person_id),
    )
    .await
    .map_err(|e| ApiError::domain(e.context("kunne ikke hente dokumentet")))?
    .ok_or(ApiError::NotFound)?;
    // Downloaded, not shown: Skatteetaten's bytes, not ours (herding.rs).
    Ok(file_response(
        Vis::Attachment,
        &name,
        &doc.content_type,
        doc.bytes,
    ))
}

/// Why Skatteetaten rejected (or warned about) a filing, read from its
/// feedback XML so the portal can say it where the filing is listed.
/// A fødselsnummer in the feedback goes out as a birth date, like
/// everywhere else outside the file.
pub async fn deviations(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, submission_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::SubledgerRead).await?;
    let rail = rail(&state)?;
    let f = db::feedback(
        &state.pool,
        company_id,
        &rail,
        submission_id,
        regnmed_db::altinn_agent::Acting::Person(person.person_id),
    )
    .await
    .map_err(|e| ApiError::domain(e.context("kunne ikke hente avvikene")))?
    .ok_or(ApiError::NotFound)?;
    let deviation = |d: &regnmed_core::contractor_payments::Deviation| {
        json!({
            "kode": d.code,
            "tekst": d.text,
            "veiledning": d.guidance,
            "alvorlighet": d.severity,
        })
    };
    let record = |r: &regnmed_core::contractor_payments::RecordDeviations| {
        // Classified by shape, not by check digit: an 11-digit number that
        // fails MOD11 is still somebody's personal number and never goes out.
        let orgnr = r.id.len() == 9 && r.id.bytes().all(|b| b.is_ascii_digit());
        let nin = (!orgnr && !r.id.is_empty()).then(|| r.id.clone());
        json!({
            "navn": r.name,
            "orgnr": orgnr.then_some(&r.id),
            "fodselsdato": birth_date(&nin),
            "d_nummer": d_number(&nin),
            "avvik": r.deviations.iter().map(deviation).collect::<Vec<_>>(),
        })
    };
    Ok(Json(json!({
        "status": f.status,
        "leveranse": f.delivery.iter().map(deviation).collect::<Vec<_>>(),
        "avviste": f.rejected.iter().map(record).collect::<Vec<_>>(),
        "varsler": f.warned.iter().map(record).collect::<Vec<_>>(),
    })))
}

pub async fn copies(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, submission_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::SubledgerRead).await?;
    let copies = db::copies(&state.pool, company_id, submission_id)
        .await
        .map_err(ApiError::domain)?
        .ok_or(ApiError::NotFound)?;
    let rows: Vec<_> = copies
        .iter()
        .map(|c| {
            let (orgnr, nin) = match &c.id {
                RecipientId::Orgnumber(o) => (Some(o.clone()), None),
                RecipientId::Nin(n) => (None, Some(n.clone())),
            };
            json!({
                "nr": c.record,
                "navn": c.name,
                "party_id": c.party_id,
                "orgnr": orgnr,
                // Never the number: that is in the recipient's own copy only.
                "fodselsdato": birth_date(&nin),
                "rapportert_kr": c.amount_kr,
                "trukket_tilbake": c.amount_kr == 0,
                "epost": c.email,
                "utsendelser": c.sent.iter().map(|(to, by, at)| json!({
                    "to": to, "sent_by": by, "sent_at": at,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(Json(json!({
        "utsending_mulig": state.mailq.is_some(),
        "kopier": rows,
    })))
}

pub async fn copy_pdf(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, submission_id, record)): Path<(Uuid, Uuid, usize)>,
) -> Result<Response, ApiError> {
    require(&state, person.person_id, company_id, Right::SubledgerRead).await?;
    let (filename, pdf) = db::copy_pdf(&state.pool, company_id, submission_id, record)
        .await
        .map_err(ApiError::domain)?
        .ok_or(ApiError::NotFound)?;
    Ok(file_response(
        Vis::Inline,
        &filename,
        "application/pdf",
        pdf,
    ))
}

/// Sending is a human's explicit action, one copy at a time, to the
/// address stored on the supplier.
pub async fn send_copy(
    State(state): State<AppState>,
    person: AuthPerson,
    Path((company_id, submission_id, record)): Path<(Uuid, Uuid, usize)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require(&state, person.person_id, company_id, Right::SubledgerWrite).await?;
    let Some(js) = &state.mailq else {
        return Err(ApiError::BadRequest(
            "e-postutsendelse er ikke konfigurert (NATS_URL)".into(),
        ));
    };
    let payload = db::copy_email_payload(&state.pool, company_id, submission_id, record)
        .await
        .map_err(ApiError::domain)?
        .ok_or(ApiError::NotFound)?;
    let id = Uuid::now_v7();
    publish(js, &OutboundMail::from_payload(id, &payload))
        .await
        .map_err(|e| ApiError::BadRequest(format!("kunne ikke legge i utsendelseskøen: {e:#}")))?;
    db::log_copy_dispatch(
        &state.pool,
        id,
        company_id,
        submission_id,
        record,
        &payload.to,
        &payload.subject,
        person.display(),
    )
    .await?;
    Ok(Json(json!({
        "utsendelse_id": id,
        "to": payload.to,
        "subject": payload.subject,
    })))
}
